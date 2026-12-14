//! The models "Better answer?" can ask: Settings › AI's (`main`, local by default) and each of Settings › Ask ›
//! Models' endpoints (their keys stay in `ask-secrets.json`, read through the vault). Every call goes through
//! `fusion_reads::llm::Client::chat`, so it is priced and held to the AI budgets (ADR-065) like any other.

use std::collections::BTreeMap;
use std::path::Path;

use fusion_config::{Result, Settings};
use fusion_reads::llm::Client;
use serde::Deserialize;
use serde_json::{Value, json};

use crate::store::value_error;

#[derive(Deserialize, Default)]
#[serde(default)]
struct AskFile {
    models: AskModels,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AskModels {
    endpoints: Vec<AskEndpoint>,
}

#[derive(Deserialize, Default, Clone)]
#[serde(default)]
struct AskEndpoint {
    id: String,
    label: String,
    provider: String,
    base_url: String,
    model: String,
}

#[derive(Deserialize, Default)]
#[serde(default)]
struct AskSecrets {
    endpoint_keys: BTreeMap<String, String>,
}

fn ask_endpoints(home: &Path) -> Vec<AskEndpoint> {
    std::fs::read_to_string(home.join("ask.json"))
        .ok()
        .and_then(|t| serde_json::from_str::<AskFile>(&t).ok())
        .map(|f| f.models.endpoints)
        .unwrap_or_default()
        .into_iter()
        .filter(|e| !e.id.trim().is_empty() && e.id != "main")
        .collect()
}

fn ask_key(home: &Path, id: &str) -> String {
    fusion_config::vault::read_to_string(home, "ask-secrets.json")
        .ok()
        .and_then(|t| serde_json::from_str::<AskSecrets>(&t).ok())
        .and_then(|s| s.endpoint_keys.get(id).cloned())
        .unwrap_or_default()
}

/// The client for an endpoint (`main` or an Ask endpoint's id), with its calls counted as `prefer` in AI spend.
pub fn client(cfg: &Settings, home: &Path, endpoint: &str) -> Result<Client> {
    let mut c = match endpoint {
        "" | "main" => Client::from_settings(cfg).map_err(|e| value_error(e.message))?,
        // the cheap model for bulk work (ADR-123)
        fusion_reads::cheap::ENDPOINT => {
            let c =
                fusion_reads::cheap::client_in(home, cfg).map_err(|e| value_error(e.message))?;
            let problem = fusion_reads::cheap::problem(home, &c);
            if !problem.is_empty() {
                return Err(value_error(format!(
                    "{problem} (Settings › AI › Cheap model)"
                )));
            }
            fusion_reads::cheap::ensure_local_price(home).map_err(value_error)?;
            c
        }
        id => {
            let e = ask_endpoints(home)
                .into_iter()
                .find(|e| e.id == id)
                .ok_or_else(|| {
                    value_error(format!(
                        "there's no model endpoint `{id}` in Settings › Ask › Models"
                    ))
                })?;
            let base = Client::from_settings(cfg).ok();
            Client::new(
                e.provider.trim(),
                &e.base_url,
                &e.model,
                &ask_key(home, id),
                "",
                base.as_ref().map_or(180.0, |b| b.timeout),
                0.7,
                base.as_ref().map_or(2000, |b| b.max_tokens),
                "",
            )
            .map_err(|e| value_error(e.message))?
        }
    };
    let problem = c.problem();
    if !problem.is_empty() {
        let whose = if matches!(endpoint, "" | "main") {
            "Settings › AI".to_string()
        } else {
            format!("Settings › Ask › Models, endpoint {endpoint}")
        };
        return Err(value_error(format!("{problem} ({whose})")));
    }
    c.endpoint = if endpoint.is_empty() {
        "main".into()
    } else {
        endpoint.to_string()
    };
    c.spend = Some(fusion_spend::Scope::default().with_source("prefer"));
    c.body_timeout = Some(900.0);
    Ok(c)
}

/// The name an answer or prompt keeps of who wrote it: `<endpoint>/<model>`.
pub fn name(c: &Client) -> String {
    format!(
        "{}/{}",
        if c.endpoint.is_empty() {
            "main"
        } else {
            &c.endpoint
        },
        c.model
    )
}

/// The models to pick from: each endpoint, its provider and model, whether it runs on this computer or the LAN
/// (free), and why it can't be used yet ('' when it can).
pub fn list(cfg: &Settings, home: &Path) -> Vec<Value> {
    let mut out = Vec::new();
    let main = Client::from_settings(cfg);
    out.push(match &main {
        Ok(c) => {
            json!({"id": "main", "label": "Settings › AI", "provider": c.provider, "model": c.model,
                        "local": local(c), "problem": c.problem()})
        }
        Err(e) => json!({"id": "main", "label": "Settings › AI", "provider": "", "model": "",
                         "local": false, "problem": e.message}),
    });
    for e in ask_endpoints(home) {
        let problem = client(cfg, home, &e.id).err().map(|e| e.message);
        let c = Client::new(
            e.provider.trim(),
            &e.base_url,
            &e.model,
            "",
            "",
            1.0,
            0.7,
            1,
            "",
        )
        .ok();
        out.push(json!({
            "id": e.id,
            "label": if e.label.trim().is_empty() { e.id.clone() } else { e.label.clone() },
            "provider": e.provider,
            "model": e.model,
            "local": c.as_ref().is_some_and(local),
            "problem": problem.unwrap_or_default(),
        }));
    }
    // the cheap model, once it is turned on (ADR-123)
    if fusion_reads::cheap::load(home).on {
        let made = fusion_reads::cheap::client_in(home, cfg);
        let problem = match &made {
            Ok(c) => fusion_reads::cheap::problem(home, c),
            Err(e) => e.message.clone(),
        };
        out.push(json!({
            "id": fusion_reads::cheap::ENDPOINT,
            "label": "Cheap model",
            "provider": fusion_reads::cheap::load(home).provider,
            "model": made.as_ref().map(|c| c.model.clone()).unwrap_or_default(),
            "local": fusion_reads::cheap::load(home).local(),
            "problem": problem,
        }));
    }
    out
}

/// A server on this computer or the LAN (free, never leaves the house).
fn local(c: &Client) -> bool {
    if fusion_reads::llm::LOCAL.contains(&c.provider.as_str()) {
        return true;
    }
    let host = c
        .base_url
        .split("://")
        .nth(1)
        .unwrap_or("")
        .split(['/', ':'])
        .next()
        .unwrap_or("");
    host == "localhost"
        || host.starts_with("127.")
        || host.starts_with("10.")
        || host.starts_with("192.168.")
        || host.ends_with(".local")
}
