//! What a registry offers, read from its folders: `marketplace.yml` at the top, `plugins/<id>/` and
//! `workflows/<id>/`. There's no index to keep: two pull requests never change the same file.

use std::path::{Path, PathBuf};

use serde::Serialize;
use serde_json::{Value, json};

use crate::registry::{Fetched, Registry};
use crate::workflow;

/// A registry's own file.
pub const FILE: &str = "marketplace.yml";

/// A registry's `marketplace.yml`.
#[derive(Clone, Debug, Default, PartialEq, Serialize)]
pub struct Meta {
    pub name: String,
    pub description: String,
}

/// One thing a registry offers.
#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct Item {
    /// `plugin` or `workflow`.
    pub kind: String,
    pub id: String,
    pub name: String,
    pub version: String,
    pub description: String,
    pub author: Value,
    pub tags: Vec<String>,
    /// The registry it's in, and the commit read.
    pub registry: String,
    pub commit: String,
    #[serde(skip)]
    pub dir: PathBuf,
    /// Its nodes (a plugin's) or the steps its flow runs (a workflow's).
    pub nodes: Vec<String>,
    /// What it asks for (hosts, programs, hooks): a plugin's own, a workflow's bundled plugins' together.
    pub asks: Value,
    /// The plugins a workflow bundles, and those it needs from elsewhere.
    pub bundles: Vec<String>,
    pub requires: Vec<String>,
    /// Its README, when it has one.
    pub readme: String,
    /// Why it can't be installed here (it doesn't read, or wants another Fusion).
    pub problems: Vec<String>,
}

impl Item {
    pub fn key(&self) -> String {
        format!("{}:{}", self.kind, self.id)
    }
}

fn readme(dir: &Path) -> String {
    std::fs::read_to_string(dir.join("README.md"))
        .map(|s| s.chars().take(20_000).collect())
        .unwrap_or_default()
}

fn merge_asks(all: &[Value]) -> Value {
    let mut out = json!({"network": [], "programs": [], "hooks": []});
    for a in all {
        for k in ["network", "programs", "hooks"] {
            for v in a[k].as_array().into_iter().flatten() {
                if let Some(list) = out[k].as_array_mut()
                    && !list.contains(v)
                {
                    list.push(v.clone());
                }
            }
        }
    }
    out
}

/// A registry's `marketplace.yml`.
pub fn meta(dir: &Path) -> Result<Meta, String> {
    let path = dir.join(FILE);
    let text = std::fs::read_to_string(&path)
        .map_err(|_| format!("it has no {FILE}: it isn't a Fusion registry"))?;
    let py = pycompat::safe_load(&text, FILE).map_err(|e| format!("{FILE}: {e}"))?;
    let v = pycompat::to_json(&py);
    match v["format"].as_u64() {
        Some(crate::FORMAT) => {}
        Some(n) => {
            return Err(format!(
                "{FILE} is format {n}; this Fusion reads format {}",
                crate::FORMAT
            ));
        }
        None => return Err(format!("{FILE} says no format (format: 1)")),
    }
    Ok(Meta {
        name: v["name"].as_str().unwrap_or_default().to_string(),
        description: v["description"].as_str().unwrap_or_default().to_string(),
    })
}

fn folders(dir: &Path) -> Vec<PathBuf> {
    let mut out: Vec<PathBuf> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .map(|e| e.path())
        .filter(|p| {
            p.is_dir()
                && !p
                    .file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with('.'))
        })
        .collect();
    out.sort();
    out
}

/// One plugin folder as an item.
pub fn plugin_item(dir: &Path, reg: &str, commit: &str, fusion: &str) -> Item {
    let folder = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    match fusion_plugins::check(dir, fusion) {
        Ok(p) => {
            let mut problems = Vec::new();
            if p.id != folder {
                problems.push(format!("its folder is `{folder}` but its id is `{}`", p.id));
            }
            Item {
                kind: "plugin".into(),
                id: p.id.clone(),
                name: if p.name.is_empty() {
                    p.id.clone()
                } else {
                    p.name.clone()
                },
                version: p.version.clone(),
                description: p.description.clone(),
                author: Value::Null,
                tags: Vec::new(),
                registry: reg.into(),
                commit: commit.into(),
                dir: dir.to_path_buf(),
                nodes: p.nodes.iter().map(|n| n.kind(&p.id)).collect(),
                asks: fusion_plugins::install::asks(&p),
                bundles: Vec::new(),
                requires: Vec::new(),
                readme: readme(dir),
                problems,
            }
        }
        Err(ps) => Item {
            kind: "plugin".into(),
            id: folder.clone(),
            name: folder,
            version: String::new(),
            description: String::new(),
            author: Value::Null,
            tags: Vec::new(),
            registry: reg.into(),
            commit: commit.into(),
            dir: dir.to_path_buf(),
            nodes: Vec::new(),
            asks: json!({}),
            bundles: Vec::new(),
            requires: Vec::new(),
            readme: readme(dir),
            problems: ps.iter().map(ToString::to_string).collect(),
        },
    }
}

/// One workflow folder as an item.
pub fn workflow_item(dir: &Path, reg: &str, commit: &str, fusion: &str) -> Item {
    let folder = dir
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or_default()
        .to_string();
    let read = workflow::read(dir);
    let checked = workflow::check(dir, fusion);
    let (w, problems, asks) = match (read, checked) {
        (Ok(w), Ok((_, plugins))) => {
            let all: Vec<Value> = plugins.iter().map(fusion_plugins::install::asks).collect();
            (Some(w), Vec::new(), merge_asks(&all))
        }
        (Ok(w), Err(p)) => (Some(w), p, json!({})),
        (Err(e), _) => (None, vec![e], json!({})),
    };
    let bundles: Vec<String> = workflow::bundled_dirs(dir)
        .iter()
        .filter_map(|d| d.file_name().and_then(|n| n.to_str()).map(str::to_string))
        .collect();
    match w {
        Some(w) => Item {
            kind: "workflow".into(),
            id: w.id.clone(),
            name: if w.name.is_empty() {
                w.id.clone()
            } else {
                w.name.clone()
            },
            version: w.version.clone(),
            description: w.description.clone(),
            author: serde_json::to_value(&w.author).unwrap_or(Value::Null),
            tags: w.tags.clone(),
            registry: reg.into(),
            commit: commit.into(),
            dir: dir.to_path_buf(),
            nodes: w.flow["nodes"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(|n| n["step"].as_str().map(str::to_string))
                .collect(),
            asks,
            bundles,
            requires: w.requires.plugins.iter().map(|n| n.id.clone()).collect(),
            readme: readme(dir),
            problems,
        },
        None => Item {
            kind: "workflow".into(),
            id: folder.clone(),
            name: folder,
            version: String::new(),
            description: String::new(),
            author: Value::Null,
            tags: Vec::new(),
            registry: reg.into(),
            commit: commit.into(),
            dir: dir.to_path_buf(),
            nodes: Vec::new(),
            asks,
            bundles,
            requires: Vec::new(),
            readme: readme(dir),
            problems,
        },
    }
}

/// Everything a fetched registry offers: plugins, then workflows, each by id.
pub fn read(reg: &Registry, f: &Fetched, fusion: &str) -> Result<(Meta, Vec<Item>), String> {
    let meta = meta(&f.dir)?;
    let mut items = Vec::new();
    for d in folders(&f.dir.join("plugins")) {
        items.push(plugin_item(&d, &reg.name, &f.commit, fusion));
    }
    for d in folders(&f.dir.join("workflows")) {
        items.push(workflow_item(&d, &reg.name, &f.commit, fusion));
    }
    Ok((meta, items))
}

/// A registry checked as its CI checks a pull request: every problem, by folder.
pub fn check(dir: &Path, fusion: &str) -> Vec<String> {
    let mut out = Vec::new();
    if let Err(e) = meta(dir) {
        out.push(e);
    }
    let reg = Registry {
        name: "check".into(),
        url: dir.to_string_lossy().into_owned(),
    };
    let f = Fetched {
        dir: dir.to_path_buf(),
        commit: "local".into(),
    };
    let mut ids = std::collections::BTreeSet::new();
    for d in folders(&dir.join("plugins")) {
        let i = plugin_item(&d, &reg.name, &f.commit, fusion);
        ids.insert(i.id.clone());
        out.extend(i.problems.iter().map(|p| format!("plugins/{}: {p}", i.id)));
    }
    for d in folders(&dir.join("workflows")) {
        let i = workflow_item(&d, &reg.name, &f.commit, fusion);
        out.extend(
            i.problems
                .iter()
                .map(|p| format!("workflows/{}: {p}", i.id)),
        );
        // a workflow that bundles a plugin the registry also offers must carry the same id for the same plugin
        for b in &i.bundles {
            if ids.contains(b) {
                let mine = fusion_plugins::check(&d.join("plugins").join(b), fusion).ok();
                let theirs = fusion_plugins::check(&dir.join("plugins").join(b), fusion).ok();
                if let (Some(m), Some(t)) = (mine, theirs)
                    && fusion_plugins::folder::compare_versions(&m.version, &t.version)
                        == std::cmp::Ordering::Less
                {
                    out.push(format!(
                        "workflows/{}: it bundles `{b}` {} but the registry has {}: bundle the newer one",
                        i.id, m.version, t.version
                    ));
                }
            }
        }
    }
    out
}
