//! Installing from a registry: a plugin as any plugin is installed (ADR-037: checked, approved, `.prev` kept); a
//! workflow's bundled plugins (and plugins it needs that the same registry offers) first, with one approval for
//! everything they ask, then its flow, turned off until the owner turns it on.

use std::path::Path;

use fusion_plugins::Home;
use fusion_plugins::install::{asks, grew, install_dir};
use serde_json::{Value, json};

use crate::catalog::Item;

/// How an install ended.
#[derive(Debug)]
pub enum Outcome {
    /// It waits for the owner: what each plugin it would install asks for (and asked before, for an update).
    NeedsApproval { asks: Vec<Value> },
    /// Installed: the plugins put in place, and a workflow's flow to save (turned off).
    Installed {
        plugins: Vec<Value>,
        flow: Option<Box<fusion_flow::Flow>>,
    },
}

impl Outcome {
    pub fn describe(&self, item: &Item) -> Value {
        match self {
            Outcome::NeedsApproval { asks } => json!({
                "installed": false, "needs_approval": true, "kind": item.kind, "id": item.id,
                "version": item.version, "name": item.name, "plugins": asks,
            }),
            Outcome::Installed { plugins, flow } => json!({
                "installed": true, "kind": item.kind, "id": item.id, "version": item.version,
                "plugins": plugins, "flow": flow.as_ref().map(|f| f.id.clone()),
                "applies": "at the next start",
            }),
        }
    }
}

/// What installing the plugin in `dir` would ask the owner, or None when it asks nothing new.
fn would_ask(home: &Home, dir: &Path, fusion: &str) -> Result<Option<Value>, String> {
    let p = fusion_plugins::check(dir, fusion).map_err(|ps| {
        format!(
            "the plugin in {} isn't one Fusion can use: {}",
            dir.display(),
            fusion_plugins::home::problems_text(&ps)
        )
    })?;
    let new = asks(&p);
    let before = fusion_plugins::check(&home.plugins_dir().join(&p.id), fusion)
        .ok()
        .map(|q| asks(&q));
    let must = match &before {
        None => true,
        Some(old) => grew(old, &new),
    };
    Ok(must.then(
        || json!({"id": p.id, "name": p.name, "version": p.version, "asks": new, "before": before}),
    ))
}

/// `item` installed into `home` (Fusion `fusion`). `approve`: the owner has seen what it asks for. `others`: the
/// registry's own plugins (for a workflow's `requires`), `have`: plugins this Fusion already has (built in or
/// installed).
pub fn install(
    home: &Home,
    item: &Item,
    others: &[Item],
    have: &[String],
    approve: bool,
    fusion: &str,
) -> Result<Outcome, String> {
    if !item.problems.is_empty() {
        return Err(format!(
            "`{}` can't be installed: {}",
            item.id,
            item.problems.join("; ")
        ));
    }
    let mut dirs = Vec::new();
    let mut flow = None;
    match item.kind.as_str() {
        "plugin" => dirs.push(item.dir.clone()),
        "workflow" => {
            let (w, _) = crate::workflow::check(&item.dir, fusion).map_err(|p| p.join("; "))?;
            dirs.extend(crate::workflow::bundled_dirs(&item.dir));
            for need in &w.requires.plugins {
                if have.contains(&need.id) {
                    continue;
                }
                match others
                    .iter()
                    .find(|o| o.kind == "plugin" && o.id == need.id && o.problems.is_empty())
                {
                    Some(o) => dirs.push(o.dir.clone()),
                    None => {
                        return Err(format!(
                            "it needs the plugin `{}`, which this Fusion doesn't have and the registry doesn't \
                             offer: install it first",
                            need.id
                        ));
                    }
                }
            }
            let mut f: fusion_flow::Flow =
                serde_json::from_value(w.flow.clone()).map_err(|e| format!("its flow: {e}"))?;
            // a workflow from elsewhere starts off: the owner turns it on
            f.enabled = false;
            flow = Some(Box::new(f));
        }
        other => return Err(format!("`{other}` isn't a kind the marketplace installs")),
    }
    let mut asked = Vec::new();
    for d in &dirs {
        if let Some(a) = would_ask(home, d, fusion)? {
            asked.push(a);
        }
    }
    if !asked.is_empty() && !approve {
        return Ok(Outcome::NeedsApproval { asks: asked });
    }
    let mut plugins = Vec::new();
    for d in &dirs {
        let o = install_dir(home, d, true, fusion)?;
        plugins.push(o.describe());
    }
    Ok(Outcome::Installed { plugins, flow })
}
