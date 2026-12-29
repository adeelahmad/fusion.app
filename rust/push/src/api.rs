//! `/api/push…`, behind the API's guard as every route is.
//!
//! - `GET /api/push`: this Fusion's public key (what a browser subscribes with), the devices told of notices (never
//!   their addresses or keys), and every kind of notification with whether they're told of it. `?for=https://…`: with
//!   a QR code (an SVG) of that address, for the phone's camera.
//! - `PUT /api/push` `{kinds: {email: true}}`: which kinds.
//! - `POST /api/push/devices` `{subscription, name, origin, id}`: this browser is told from now on (`id`: what it was
//!   called the last time).
//! - `DELETE /api/push/devices/{id}`: no longer.
//! - `POST /api/push/devices/{id}/test`: a notice to that one now, and what came of it.

use std::path::Path;
use std::sync::Arc;

use fusion_config::{PyError, Result};
use fusion_reads::api::{Api, Reply, Request};
use fusion_resources::model::py_of_json;
use serde_json::{Map, Value, json};

use crate::devices;
use crate::key::Key;
use crate::send::{self, Came, Note};

pub const ROUTES: [&str; 5] = [
    "GET /api/push",
    "PUT /api/push",
    "POST /api/push/devices",
    "DELETE /api/push/devices/{id}",
    "POST /api/push/devices/{id}/test",
];

/// A route of these, answered; None for any other (`fusion_reads::api::Extra`).
pub fn route(api: &Arc<Api>, route: &str, req: &Request) -> Option<Result<Reply>> {
    if !ROUTES.contains(&route) {
        return None;
    }
    Some(Ok(match answer(api, route, req) {
        Ok(v) => Reply::ok(py_of_json(&v)),
        Err(e) => {
            let status = match e.kind {
                "KeyError" => 404,
                "ValueError" => 400,
                _ => 500,
            };
            fusion_reads::api::fail(&e.message, status)
        }
    }))
}

fn bad(m: impl Into<String>) -> PyError {
    PyError::new("ValueError", m)
}

fn server(m: String) -> PyError {
    PyError::new("RuntimeError", m)
}

fn body(req: &Request) -> Result<Map<String, Value>> {
    match serde_json::from_slice(&req.body) {
        Ok(Value::Object(m)) => Ok(m),
        _ => Err(bad("the body is a JSON object")),
    }
}

fn view(home: &Path) -> Result<Value> {
    let kept = devices::load(home);
    Ok(json!({
        "key": Key::of(home).map_err(server)?.public(),
        "devices": kept.devices.iter().map(devices::shown).collect::<Vec<_>>(),
        "kinds": devices::kinds().iter().map(|(kind, label)| json!({
            "kind": kind, "label": label, "on": kept.tells(kind), "usual": devices::TOLD.contains(kind),
        })).collect::<Vec<_>>(),
    }))
}

/// A QR code of an https address.
fn qr(address: &str) -> Result<String> {
    use qrcode::render::svg;
    if !address.starts_with("https://") || address.len() > 500 {
        return Err(bad("for: an https address"));
    }
    let code = qrcode::QrCode::new(address.as_bytes())
        .map_err(|e| bad(format!("that address doesn't fit in a QR code: {e}")))?;
    Ok(code
        .render::<svg::Color<'_>>()
        .min_dimensions(200, 200)
        .quiet_zone(true)
        .build())
}

fn answer(api: &Arc<Api>, route: &str, req: &Request) -> Result<Value> {
    let home = fusion_reads::api::home(api);
    let id = req.param("id").to_string();
    let missing = || PyError::new("KeyError", "that device isn't told of notices");
    match route {
        "GET /api/push" => {
            let mut v = view(&home)?;
            if let Some(address) = req.q("for") {
                v["qr"] = json!(qr(address)?);
            }
            Ok(v)
        }
        "PUT /api/push" => {
            let b = body(req)?;
            let Some(Value::Object(kinds)) = b.get("kinds") else {
                return Err(bad("kinds: {kind: true or false}"));
            };
            let mut set = Vec::new();
            for (k, on) in kinds {
                let known = devices::kinds().iter().any(|(kind, _)| kind == k);
                let Some(on) = on.as_bool().filter(|_| known) else {
                    return Err(bad(format!(
                        "{k:?} isn't a kind of notification, or isn't true or false"
                    )));
                };
                set.push((k.clone(), on));
            }
            devices::change(&home, |k| k.kinds.extend(set)).map_err(server)?;
            view(&home)
        }
        "POST /api/push/devices" => {
            let b = body(req)?;
            let now = send::now();
            let d = devices::read(&b, now).map_err(bad)?;
            let id = devices::keep(&home, d, b.get("id").and_then(Value::as_str)).map_err(bad)?;
            let mut v = view(&home)?;
            v["id"] = json!(id);
            Ok(v)
        }
        "DELETE /api/push/devices/{id}" => {
            let gone = devices::change(&home, |k| {
                let n = k.devices.len();
                k.devices.retain(|d| d.id != id);
                k.devices.len() < n
            })
            .map_err(server)?;
            if gone { view(&home) } else { Err(missing()) }
        }
        _ => {
            let kept = devices::load(&home);
            let d = kept
                .devices
                .iter()
                .find(|d| d.id == id)
                .ok_or_else(missing)?;
            let note = Note {
                tag: "fusion-test".into(),
                title: "Fusion can reach this device".into(),
                body: "Notices come here from now on. An Apple Watch worn with an iPhone shows them too."
                    .into(),
                link: "/settings/notifications".into(),
                kind: "test".into(),
                again: false,
            };
            let came = send::send(&home, d, &note);
            send::noted(&home, &id, &came);
            let mut v = view(&home)?;
            v["sent"] = json!(came == Came::Taken);
            Ok(v)
        }
    }
}
