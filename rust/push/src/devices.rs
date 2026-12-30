//! The phones, tablets and browsers told of notices, and which kinds (`push.json` in Fusion's home, for the owner's
//! eyes only: with a device's address and this Fusion's key, it could be sent to).

use std::path::Path;
use std::sync::Mutex;

use base64::Engine as _;
use base64::engine::general_purpose::{URL_SAFE, URL_SAFE_NO_PAD as B64};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};
use url::Url;

pub const FILE: &str = "push.json";
/// The kinds a phone is told of unless the owner says otherwise: the ones that can't wait for them to be at the
/// computer. Any other kind (`fusion_reads::notify::KINDS`) can be turned on.
pub const TOLD: [&str; 5] = ["email", "approval", "event", "briefing", "agent"];
/// Every kind a phone can be told of, with what the page calls it: the ones told unless the owner says otherwise first.
/// (An approval has no setting of its own among the notifications: it's always told.)
pub fn kinds() -> Vec<(&'static str, &'static str)> {
    let mut all = vec![("approval", "Something waits for your yes or no")];
    all.extend(
        fusion_reads::notify::KINDS
            .iter()
            .map(|(kind, label, ..)| (*kind, *label)),
    );
    all.sort_by_key(|(kind, _)| TOLD.iter().position(|t| t == kind).unwrap_or(TOLD.len()));
    all
}

/// The most devices kept.
pub const MOST: usize = 20;

/// The services that carry a notice: Apple, Google (Chrome, Android), Mozilla, Microsoft.
const CARRIERS: [(&str, &str); 4] = [
    ("push.apple.com", "Apple"),
    ("fcm.googleapis.com", "Google"),
    ("push.services.mozilla.com", "Mozilla"),
    ("notify.windows.com", "Microsoft"),
];

/// A device: where to send, and what locks what's sent to it.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Device {
    pub id: String,
    pub name: String,
    pub endpoint: String,
    /// Its public key and the secret it made for this Fusion, as its browser gave them.
    pub p256dh: String,
    pub auth: String,
    /// The address Fusion was open at on it, which a notice opens.
    pub origin: String,
    pub added: f64,
    /// The last notice its carrier took.
    pub told: Option<f64>,
    /// Why the last one didn't go, in plain words.
    pub problem: Option<String>,
    /// Its carrier said it's gone (the app was deleted, or notices were turned off): not sent to any more.
    pub gone: bool,
}

/// What's kept.
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Kept {
    pub devices: Vec<Device>,
    /// The kinds the owner turned on or off; the rest are as [`TOLD`] has them.
    pub kinds: std::collections::BTreeMap<String, bool>,
}

impl Kept {
    pub fn tells(&self, kind: &str) -> bool {
        self.kinds
            .get(kind)
            .copied()
            .unwrap_or_else(|| TOLD.contains(&kind))
    }
}

pub fn load(home: &Path) -> Kept {
    std::fs::read(home.join(FILE))
        .ok()
        .and_then(|b| serde_json::from_slice(&b).ok())
        .unwrap_or_default()
}

/// The kept file changed by `f`, one change at a time.
pub fn change<T>(home: &Path, f: impl FnOnce(&mut Kept) -> T) -> Result<T, String> {
    static ONE: Mutex<()> = Mutex::new(());
    let _one = ONE.lock().unwrap_or_else(|e| e.into_inner());
    let mut kept = load(home);
    let was = kept.clone();
    let out = f(&mut kept);
    if kept != was {
        let text = serde_json::to_vec_pretty(&kept).map_err(|e| e.to_string())?;
        fusion_config::vault::write_disk(&home.join(FILE), &text, true)
            .map_err(|e| format!("the devices can't be saved ({FILE}): {e}"))?;
    }
    Ok(out)
}

/// A stand-in carrier on this computer, for tests: `http://127.0.0.1:PORT`.
fn stand_in(u: &Url) -> bool {
    std::env::var("FUSION_PUSH_STAND_IN").is_ok_and(|s| {
        Url::parse(&s).is_ok_and(|s| {
            s.origin() == u.origin() && matches!(s.host_str(), Some("127.0.0.1" | "localhost"))
        })
    })
}

/// Who carries what's sent to this address, and its origin (what a signature is for). An address anywhere else is
/// refused: a page could otherwise have this computer send to any other.
pub fn carrier(endpoint: &str) -> Result<(&'static str, String), String> {
    let refused = || {
        "this browser's notices go through a service Fusion doesn't know (it knows Apple's, Google's, Mozilla's and \
         Microsoft's)"
            .to_string()
    };
    let u = Url::parse(endpoint).map_err(|_| refused())?;
    let origin = u.origin().ascii_serialization();
    if stand_in(&u) {
        return Ok(("a stand-in", origin));
    }
    let host = u.host_str().unwrap_or_default();
    let plain = u.scheme() == "https"
        && u.port().is_none()
        && u.username().is_empty()
        && u.password().is_none();
    CARRIERS
        .iter()
        .find(|(d, _)| plain && (host == *d || host.ends_with(&format!(".{d}"))))
        .map(|(_, who)| (*who, origin))
        .ok_or_else(refused)
}

/// Bytes a browser wrote in base64, with or without its padding.
pub fn bytes(t: &str) -> Option<Vec<u8>> {
    let t = t.trim();
    B64.decode(t.trim_end_matches('='))
        .or_else(|_| URL_SAFE.decode(t))
        .ok()
}

/// The page's own address, which a notice opens: `https://…`, or this computer's.
fn origin_of(t: &str) -> Option<String> {
    let u = Url::parse(t).ok()?;
    let here = matches!(u.host_str(), Some("127.0.0.1" | "localhost" | "[::1]"));
    (u.scheme() == "https" || (u.scheme() == "http" && here))
        .then(|| u.origin().ascii_serialization())
}

/// A device out of what its page sent: `{subscription: {endpoint, keys: {p256dh, auth}}, name, origin}`.
pub fn read(b: &Map<String, Value>, now: f64) -> Result<Device, String> {
    let at = |v: &Value, k: &str| v[k].as_str().unwrap_or_default().trim().to_string();
    let given = b.get("subscription").cloned().unwrap_or(Value::Null);
    let all = Value::Object(b.clone());
    let (endpoint, keys) = (at(&given, "endpoint"), &given["keys"]);
    if endpoint.is_empty() || endpoint.len() > 2048 {
        return Err("subscription: what the browser's pushManager.subscribe gave".into());
    }
    carrier(&endpoint)?;
    let (p256dh, auth) = (at(keys, "p256dh"), at(keys, "auth"));
    let key = bytes(&p256dh).and_then(|k| p256::PublicKey::from_sec1_bytes(&k).ok());
    if key.is_none() || bytes(&auth).is_none_or(|a| a.len() != 16) {
        return Err("subscription: its keys (p256dh and auth) aren't a browser's".into());
    }
    let origin = origin_of(&at(&all, "origin"))
        .ok_or("origin: the https address Fusion is open at on this device")?;
    let name: String = at(&all, "name").chars().take(60).collect();
    Ok(Device {
        id: String::new(),
        name: if name.is_empty() {
            "A device".into()
        } else {
            name
        },
        endpoint,
        p256dh,
        auth,
        origin,
        added: now,
        ..Device::default()
    })
}

/// The device kept: in place of the same one (by its address, or by the id its page remembers); its id.
pub fn keep(home: &Path, d: Device, was: Option<&str>) -> Result<String, String> {
    let mut id = [0u8; 8];
    getrandom::fill(&mut id).map_err(|e| e.to_string())?;
    let fresh = B64.encode(id);
    change(home, |k| {
        let same = |o: &Device| o.endpoint == d.endpoint || was.is_some_and(|w| o.id == w);
        let old = k.devices.iter().find(|o| same(o)).cloned();
        let (id, added) = old.map_or((fresh, d.added), |o| (o.id, o.added));
        k.devices.retain(|o| !same(o));
        if k.devices.len() >= MOST {
            return Err(format!("{MOST} devices are told already: remove one first"));
        }
        k.devices.push(Device {
            id: id.clone(),
            added,
            ..d
        });
        Ok(id)
    })?
}

/// A device as the app shows it: never its address or keys.
pub fn shown(d: &Device) -> Value {
    json!({
        "id": d.id, "name": d.name, "added": d.added, "told": d.told, "problem": d.problem, "gone": d.gone,
        "through": carrier(&d.endpoint).map(|(who, _)| who).unwrap_or("unknown"), "origin": d.origin,
    })
}
