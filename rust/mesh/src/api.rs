//! `/api/mesh…`, behind the API's guard as every route is (listed in rust/app's rust-anything.json), answered by
//! [`route`], which the app adds with `fusion_reads::api::add_handler`.
//!
//! - `GET /api/mesh`: the settings, the CA, every device (with its certificates' dates and fingerprints), the
//!   blocklist and where devices reach this machine.
//! - `PUT /api/mesh`: `{enabled, port, public_addresses, network}`, each optional. Turning it on makes the CA and this
//!   machine's certificate the first time. The network changes only before anything is signed.
//! - `POST /api/mesh/devices`: `{name, kind, public_key}` (kind phone, laptop or fusion; without `public_key`
//!   Fusion makes the key pair and answers the private key this once). Answers the device and how it joins
//!   ([`joining`]).
//! - `GET /api/mesh/devices/{id}`: the device and how it joins (never a private key).
//! - `PUT /api/mesh/devices/{id}`: `{name}`, `{revoked: true|false}` (false is the undo) or `{renew: true}`.
//! - `DELETE /api/mesh/devices/{id}`: forget a revoked device whose certificate has expired.
//! - `POST /api/mesh/reset`: throw the mesh away (only while it's off).
//! - `POST /api/mesh/phone`: `{name}` (optional): Add a phone in one QR ([`crate::phone`]): turns the mesh on, opens
//!   a one-time join link for 10 minutes. `GET` says how it's going (waiting, joined, expired, cancelled); `DELETE`
//!   stops it.

use std::path::Path;
use std::sync::Arc;

use fusion_config::Result;
use fusion_reads::api::{Api, Reply, Request};
use serde_json::{Map, Value, json};

use crate::enroll;
use crate::mesh::{self, Device, Done, KINDS, Problem, State, THIS};
use crate::phone;

pub const ROUTES: [&str; 10] = [
    "GET /api/mesh",
    "PUT /api/mesh",
    "POST /api/mesh/devices",
    "GET /api/mesh/devices/{id}",
    "PUT /api/mesh/devices/{id}",
    "DELETE /api/mesh/devices/{id}",
    "POST /api/mesh/reset",
    "GET /api/mesh/phone",
    "POST /api/mesh/phone",
    "DELETE /api/mesh/phone",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    let home = fusion_reads::api::home(api);
    Some(Ok(match answer(&home, route, req, now()) {
        Ok(v) => Reply::ok(fusion_resources::model::py_of_json(&v)),
        Err(f) => fusion_reads::api::fail(&f.message, f.status),
    }))
}

/// Unix seconds now.
pub fn now() -> i64 {
    std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_secs() as i64)
}

fn body(req: &Request) -> Done<Map<String, Value>> {
    if req.body.iter().all(u8::is_ascii_whitespace) {
        return Ok(Map::new());
    }
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        Ok(_) => Err(Problem::bad("the body is a JSON object")),
        Err(e) => Err(Problem::bad(format!("the body isn't JSON: {e}"))),
    }
}

fn header<'a>(req: &'a Request, name: &str) -> Option<&'a str> {
    req.headers
        .iter()
        .find(|(n, _)| n == name)
        .map(|(_, v)| v.as_str())
}

/// The host the person opened the web app at.
fn seen_host(req: &Request) -> Option<&str> {
    header(req, "x-forwarded-host").or_else(|| header(req, "host"))
}

/// A device as lists show it.
pub fn shown(d: &Device, now: i64) -> Value {
    json!({
        "id": d.id,
        "name": d.name,
        "kind": d.kind,
        "address": d.address,
        "address6": d.certs.address6(),
        "groups": d.groups,
        "public_key": d.public_key,
        "this": d.id == THIS,
        "added": d.added,
        "revoked": d.revoked,
        "fingerprints": d.certs.fingerprints,
        "not_before": d.certs.not_before,
        "not_after": d.certs.not_after,
        "expired": d.certs.not_after < now,
        "days_left": (d.certs.not_after - now).div_euclid(86_400),
    })
}

/// The mesh as `GET /api/mesh` answers it.
pub fn status(s: &State, seen: Option<&str>, now: i64) -> Value {
    json!({
        "enabled": s.settings.enabled,
        "port": s.settings.port,
        "public_addresses": s.settings.public_addresses,
        "network": s.network,
        "network6": s.network6,
        "ca": s.ca.as_ref().map(|c| json!({
            "name": c.name,
            "fingerprints": c.certs.fingerprints,
            "not_after": c.certs.not_after,
            "pem": c.certs.pem(),
        })),
        "devices": s.devices.iter().map(|d| shown(d, now)).collect::<Vec<_>>(),
        "blocklist": s.blocklist(),
        "lighthouses": enroll::lighthouse_addresses(s, seen),
        "kinds": KINDS,
        // ADR-102: nodes join by themselves unless turned off; this machine as a member of another Fusion's mesh
        "auto_nodes": s.settings.auto_nodes,
        "ipv6": s.settings.ipv6,
        "member": s.member.as_ref().map(|m| json!({
            "hub": m.hub,
            "address": m.address,
            "address6": s.own_address6(),
            "joined": m.joined,
            "not_after": m.certs.not_after,
            "lighthouses": m.lighthouses,
        })),
        "tunnel": crate::tunnel::status(),
    })
}

/// How a device joins: its certificates and the CA as PEM and as QR codes, a Nebula config and the steps.
pub fn joining(
    s: &State,
    d: &Device,
    private_key: Option<&str>,
    seen: Option<&str>,
    now: i64,
) -> Done<Value> {
    let ca =
        s.ca.as_ref()
            .ok_or_else(|| Problem::server("the mesh has no CA yet"))?;
    let lighthouses = enroll::lighthouse_addresses(s, seen);
    let this = s.device(THIS)?;
    let cert_pem = d.certs.pem();
    let ca_pem = ca.certs.pem();
    let mut v = json!({
        "device": shown(d, now),
        "cert_pem": cert_pem,
        "ca_pem": ca_pem,
        "cert_qr": enroll::qr_svg(&cert_pem)?,
        "ca_qr": enroll::qr_svg(&ca_pem)?,
        "lighthouse": {"address": this.address, "reach": lighthouses},
        "config": enroll::nebula_config(s, d, private_key, seen)?,
        "steps": enroll::steps(d, private_key.is_some(), &lighthouses, &this.address),
    });
    if let (Some(k), Some(o)) = (private_key, v.as_object_mut()) {
        o.insert("private_key_pem".into(), json!(k));
        o.insert("private_key_qr".into(), json!(enroll::qr_svg(k)?));
        o.insert(
            "private_key_note".into(),
            json!("Shown this once: Fusion doesn't keep it."),
        );
    }
    Ok(v)
}

fn strings(v: &Value, what: &str) -> Done<Vec<String>> {
    match v {
        Value::Array(a) => a
            .iter()
            .map(|x| {
                x.as_str()
                    .map(String::from)
                    .ok_or_else(|| Problem::bad(format!("{what}: a list of text")))
            })
            .collect(),
        Value::String(s) => Ok(s.split([',', '\n']).map(str::to_string).collect()),
        Value::Null => Ok(Vec::new()),
        _ => Err(Problem::bad(format!("{what}: a list of text"))),
    }
}

/// Every route, on a home: what the CLI and the MCP call too.
pub fn answer(home: &Path, route: &str, req: &Request, now: i64) -> Done<Value> {
    let id = req.params.get("id").cloned().unwrap_or_default();
    let seen = seen_host(req);
    match route {
        "GET /api/mesh" => Ok(status(&mesh::load(home)?, seen, now)),
        "PUT /api/mesh" => {
            let b = body(req)?;
            let port = match b.get("port") {
                None | Some(Value::Null) => None,
                Some(v) => Some(
                    v.as_u64()
                        .and_then(|p| u16::try_from(p).ok())
                        .ok_or_else(|| Problem::bad("port: 1 to 65535"))?,
                ),
            };
            let public = b
                .get("public_addresses")
                .map(|v| strings(v, "public_addresses"))
                .transpose()?;
            let network = match b.get("network") {
                None | Some(Value::Null) => None,
                Some(Value::String(n)) => Some(n.clone()),
                Some(_) => return Err(Problem::bad("network: like 10.73.0.0/16")),
            };
            if port.is_some() || public.is_some() || network.is_some() {
                mesh::set(home, port, public, network)?;
            }
            if let Some(on) = b.get("auto_nodes") {
                let on = on
                    .as_bool()
                    .ok_or_else(|| Problem::bad("auto_nodes: true or false"))?;
                mesh::set_auto_nodes(home, on)?;
            }
            if let Some(on) = b.get("ipv6") {
                let on = on
                    .as_bool()
                    .ok_or_else(|| Problem::bad("ipv6: true or false"))?;
                mesh::set_ipv6(home, on, now)?;
            }
            if b.get("leave").and_then(Value::as_bool) == Some(true) {
                mesh::leave(home)?;
                // left by hand: it doesn't join again by itself until turned back on
                mesh::set_auto_nodes(home, false)?;
            }
            if let Some(on) = b.get("enabled") {
                let on = on
                    .as_bool()
                    .ok_or_else(|| Problem::bad("enabled: true or false"))?;
                mesh::enable(home, on, now)?;
            }
            Ok(status(&mesh::load(home)?, seen, now))
        }
        "POST /api/mesh/devices" => {
            let b = body(req)?;
            let text = |k: &str| {
                b.get(k)
                    .and_then(Value::as_str)
                    .unwrap_or_default()
                    .to_string()
            };
            let kind = match text("kind") {
                k if k.is_empty() => "phone".to_string(),
                k => k,
            };
            let public = text("public_key");
            let added = mesh::add_device(home, &text("name"), &kind, Some(public.as_str()), now)?;
            let s = mesh::load(home)?;
            joining(
                &s,
                &added.device,
                added.private_key_pem.as_deref(),
                seen,
                now,
            )
        }
        "GET /api/mesh/devices/{id}" => {
            let s = mesh::load(home)?;
            let d = s.device(&id)?.clone();
            joining(&s, &d, None, seen, now)
        }
        "PUT /api/mesh/devices/{id}" => {
            let b = body(req)?;
            if let Some(n) = b.get("name").and_then(Value::as_str) {
                mesh::rename(home, &id, n)?;
            }
            if let Some(r) = b.get("revoked") {
                let on = r
                    .as_bool()
                    .ok_or_else(|| Problem::bad("revoked: true or false"))?;
                mesh::revoke(home, &id, on, now)?;
            }
            if b.get("renew").and_then(Value::as_bool) == Some(true) {
                mesh::renew(home, &id, now)?;
            }
            let s = mesh::load(home)?;
            let d = s.device(&id)?.clone();
            joining(&s, &d, None, seen, now)
        }
        "DELETE /api/mesh/devices/{id}" => {
            mesh::remove(home, &id, now)?;
            Ok(status(&mesh::load(home)?, seen, now))
        }
        "GET /api/mesh/phone" => phone::status(now),
        "POST /api/mesh/phone" => {
            let b = body(req)?;
            phone::start(home, b.get("name").and_then(Value::as_str), now)
        }
        "DELETE /api/mesh/phone" => phone::cancel(now),
        "POST /api/mesh/reset" => {
            mesh::reset(home)?;
            Ok(status(&mesh::load(home)?, seen, now))
        }
        _ => Err(Problem::missing(format!("no route {route}"))),
    }
}

/// A request with a body and an id, for callers outside HTTP (the CLI, the MCP).
pub fn request(method: &str, id: Option<&str>, body: &Value) -> Request {
    let mut params = std::collections::HashMap::new();
    if let Some(i) = id {
        params.insert("id".to_string(), i.to_string());
    }
    Request {
        method: method.into(),
        params,
        query: Vec::new(),
        headers: Vec::new(),
        body: if body.is_null() {
            Vec::new()
        } else {
            serde_json::to_vec(body).unwrap_or_default()
        },
        scheme: "http".into(),
    }
}
