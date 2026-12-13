//! `fusion mesh …`: the same as Settings › Mesh, on the command line, on this machine's home.

use std::path::Path;

use serde_json::{Value, json};

use crate::api;
use crate::mesh::{Done, Problem};

pub const USAGE: &str = "fusion mesh                      the mesh: on or off, the CA, the devices
fusion mesh on | off             take part in the mesh (on makes the CA the first time)
fusion mesh add NAME [--kind phone|laptop|fusion] [--key FILE|TEXT] [--config FILE]
                                 sign a device; without --key Fusion makes its key (shown once)
fusion mesh show ID [--config FILE]   a device's certificates, how it joins, its Nebula config
fusion mesh revoke ID | restore ID | renew ID | remove ID
fusion mesh set [--port N] [--public HOST:PORT,...] [--network CIDR]";

fn flag(words: &[String], name: &str) -> Option<String> {
    words
        .iter()
        .position(|w| w == name)
        .and_then(|i| words.get(i + 1).cloned())
}

fn positional(words: &[String]) -> Vec<&String> {
    let mut out = Vec::new();
    let mut skip = false;
    for w in words {
        if skip {
            skip = false;
        } else if w.starts_with("--") {
            skip = true;
        } else {
            out.push(w);
        }
    }
    out
}

fn devices(v: &Value) -> String {
    let mut out = String::new();
    for d in v["devices"].as_array().into_iter().flatten() {
        let state = if !d["revoked"].is_null() {
            "revoked".to_string()
        } else if d["expired"] == json!(true) {
            "expired".to_string()
        } else {
            format!("{} days left", d["days_left"])
        };
        out.push_str(&format!(
            "  {:<16} {:<22} {:<7} {:<12} {}\n",
            d["id"].as_str().unwrap_or_default(),
            d["name"].as_str().unwrap_or_default(),
            d["kind"].as_str().unwrap_or_default(),
            d["address"].as_str().unwrap_or_default(),
            state
        ));
    }
    out
}

fn summary(v: &Value) -> String {
    let mut out = format!(
        "The mesh is {} (network {}, port {}).\n",
        if v["enabled"] == json!(true) {
            "on"
        } else {
            "off"
        },
        v["network"].as_str().unwrap_or_default(),
        v["port"]
    );
    match v["ca"]["name"].as_str() {
        Some(n) => out.push_str(&format!("CA: {n}\n")),
        None => out.push_str("No CA yet: `fusion mesh on` or `fusion mesh add NAME` makes it.\n"),
    }
    let reach: Vec<&str> = v["lighthouses"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(Value::as_str)
        .collect();
    if !reach.is_empty() {
        out.push_str(&format!(
            "Devices reach this machine at {}.\n",
            reach.join(", ")
        ));
    }
    if v["devices"].as_array().is_some_and(|a| !a.is_empty()) {
        out.push_str("Devices:\n");
        out.push_str(&devices(v));
    }
    out
}

fn joined(v: &Value, config_to: Option<String>) -> Done<String> {
    let d = &v["device"];
    let mut out = format!(
        "{} ({}) is {} in the mesh.\n",
        d["name"].as_str().unwrap_or_default(),
        d["kind"].as_str().unwrap_or_default(),
        d["address"].as_str().unwrap_or_default()
    );
    if let Some(k) = v["private_key_pem"].as_str() {
        out.push_str("\nIts private key (shown this once; Fusion doesn't keep it):\n");
        out.push_str(k);
    }
    out.push_str("\nIts certificate:\n");
    out.push_str(v["cert_pem"].as_str().unwrap_or_default());
    out.push_str("\nThe CA:\n");
    out.push_str(v["ca_pem"].as_str().unwrap_or_default());
    out.push_str("\nTo join:\n");
    for (i, s) in v["steps"].as_array().into_iter().flatten().enumerate() {
        out.push_str(&format!(
            "  {}. {}\n",
            i + 1,
            s.as_str().unwrap_or_default()
        ));
    }
    if let Some(f) = config_to {
        std::fs::write(&f, v["config"].as_str().unwrap_or_default())
            .map_err(|e| Problem::server(format!("can't write {f}: {e}")))?;
        out.push_str(&format!("\nThe Nebula config is in {f}.\n"));
    } else {
        out.push_str(
            "\nThe QR codes are in Settings › Mesh; --config FILE writes a Nebula config.\n",
        );
    }
    Ok(out)
}

/// Runs `fusion mesh <words>` on `home`; the text to print.
pub fn run(home: &Path, words: &[String], now: i64) -> Done<String> {
    let pos = positional(words);
    let first = pos.first().map(|s| s.as_str()).unwrap_or("status");
    let call = |route: &str, id: Option<&str>, body: Value| {
        let method = route.split(' ').next().unwrap_or("GET");
        api::answer(home, route, &api::request(method, id, &body), now)
    };
    let id = || -> Done<&str> {
        pos.get(1)
            .map(|s| s.as_str())
            .ok_or_else(|| Problem::bad(format!("give the device's id: fusion mesh {first} ID")))
    };
    match first {
        "status" => Ok(summary(&call("GET /api/mesh", None, Value::Null)?)),
        "on" | "off" => Ok(summary(&call(
            "PUT /api/mesh",
            None,
            json!({"enabled": first == "on"}),
        )?)),
        "add" => {
            let name = pos[1..]
                .iter()
                .map(|s| s.as_str())
                .collect::<Vec<_>>()
                .join(" ");
            let key = match flag(words, "--key") {
                Some(k) if Path::new(&k).is_file() => std::fs::read_to_string(&k)
                    .map_err(|e| Problem::bad(format!("can't read {k}: {e}")))?,
                Some(k) => k,
                None => String::new(),
            };
            let kind = flag(words, "--kind").unwrap_or_else(|| "phone".into());
            let v = call(
                "POST /api/mesh/devices",
                None,
                json!({"name": name, "kind": kind, "public_key": key}),
            )?;
            joined(&v, flag(words, "--config"))
        }
        "show" => joined(
            &call("GET /api/mesh/devices/{id}", Some(id()?), Value::Null)?,
            flag(words, "--config"),
        ),
        "revoke" | "restore" => {
            let v = call(
                "PUT /api/mesh/devices/{id}",
                Some(id()?),
                json!({"revoked": first == "revoke"}),
            )?;
            Ok(format!(
                "{} is {}.\n",
                v["device"]["name"].as_str().unwrap_or_default(),
                if first == "revoke" {
                    "revoked (undo: fusion mesh restore ID)"
                } else {
                    "restored"
                }
            ))
        }
        "renew" => joined(
            &call(
                "PUT /api/mesh/devices/{id}",
                Some(id()?),
                json!({"renew": true}),
            )?,
            flag(words, "--config"),
        ),
        "remove" => {
            call("DELETE /api/mesh/devices/{id}", Some(id()?), Value::Null)?;
            Ok("Removed.\n".into())
        }
        "set" => {
            let mut b = serde_json::Map::new();
            if let Some(p) = flag(words, "--port") {
                b.insert(
                    "port".into(),
                    json!(
                        p.parse::<u64>()
                            .map_err(|_| Problem::bad("--port: a number"))?
                    ),
                );
            }
            if let Some(p) = flag(words, "--public") {
                b.insert("public_addresses".into(), json!(p));
            }
            if let Some(n) = flag(words, "--network") {
                b.insert("network".into(), json!(n));
            }
            Ok(summary(&call("PUT /api/mesh", None, Value::Object(b))?))
        }
        "help" | "-h" | "--help" => Ok(format!("{USAGE}\n")),
        other => Err(Problem::bad(format!("no mesh command {other:?}\n{USAGE}"))),
    }
}
