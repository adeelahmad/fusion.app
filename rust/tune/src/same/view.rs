//! The "same or not" adapters in use (ADR-082): `<home>/tune/same.json`, `{<kind>: {base, adapter}}`, written under
//! another name and renamed, and told to `fusion_reads::rag::set_view` so faces, voices and pictures compare their
//! prints through them. The stored prints never change; switching back is one call.

use std::path::{Path, PathBuf};
use std::sync::Arc;

use fusion_catalogue::Store;
use fusion_config::Result;
use serde_json::{Map, Value, json};

use super::{Kind, adapter};
use crate::store::lookup_error;

pub fn path(home: &Path) -> PathBuf {
    crate::adapter::dir(home).join("same.json")
}

fn read(home: &Path) -> Map<String, Value> {
    fusion_crypt::door::read_to_string(path(home))
        .ok()
        .and_then(|t| serde_json::from_str::<Value>(&t).ok())
        .and_then(|v| v.as_object().cloned())
        .unwrap_or_default()
}

/// The adapter in use for a kind, and its base model: None for the model as it is.
pub fn active(home: &Path, kind: Kind) -> Option<(String, String)> {
    let m = read(home);
    let e = m.get(kind.name())?;
    Some((
        e.get("base")?.as_str()?.to_string(),
        e.get("adapter")?.as_str()?.to_string(),
    ))
}

/// What `same.json` says, told to search's hook (as Fusion starts): the adapters that can't be read are left out
/// (and said so in the log).
pub fn load(home: &Path) {
    for kind in Kind::ALL {
        if let Some((base, name)) = active(home, kind) {
            match crate::adapter::load(home, &name) {
                Ok(a) => fusion_reads::rag::set_view(&base, Some(Arc::new(a))),
                Err(e) => log::warn!(
                    "the {} adapter in use ({name}) can't be read: {}",
                    kind.name(),
                    e.message
                ),
            }
        }
    }
}

/// `kind` switched to the adapter `name` (None: the model as it is): what is in use now.
pub fn switch(st: &Store, home: &Path, kind: Kind, name: Option<&str>) -> Result<Value> {
    // what to switch to, checked before anything changes
    let to = match name {
        Some(name) => {
            let (k, base) = adapter(st, name)?
                .ok_or_else(|| lookup_error(format!("there's no same-or-not adapter {name}")))?;
            if k != kind {
                return Err(crate::store::value_error(format!(
                    "{name} is for {}s, not {}s",
                    k.name(),
                    kind.name()
                )));
            }
            Some((name, base, crate::adapter::load(home, name)?))
        }
        None => None,
    };
    let before = active(home, kind);
    let mut m = read(home);
    match &to {
        Some((name, base, _)) => {
            m.insert(kind.name().into(), json!({"base": base, "adapter": name}));
        }
        None => {
            m.remove(kind.name());
        }
    }
    crate::adapter::write_atomic(&path(home), Value::Object(m).to_string().as_bytes())?;
    if let Some((base, _)) = before {
        fusion_reads::rag::set_view(&base, None);
    }
    if let Some((_, base, a)) = to {
        fusion_reads::rag::set_view(&base, Some(Arc::new(a)));
    }
    Ok(json!({"kind": kind.name(), "adapter": name}))
}
