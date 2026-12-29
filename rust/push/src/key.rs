//! The key this Fusion signs what it sends with (RFC 8292, "VAPID"), so a device takes notices from this Fusion and
//! nobody else. Made at the first use and kept with the other secrets; the devices are bound to it, so it's never made
//! again while it can be read.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{LazyLock, Mutex};

use base64::Engine as _;
use base64::engine::general_purpose::URL_SAFE_NO_PAD as B64;
use p256::SecretKey;
use p256::ecdsa::signature::Signer;
use p256::ecdsa::{Signature, SigningKey};
use p256::elliptic_curve::Generate;
use p256::elliptic_curve::sec1::ToSec1Point;
use serde_json::{Value, json};

pub const FILE: &str = "push-key.json";
/// Who to write to about what this sends, as the carriers ask for: the project, never the owner.
const CONTACT: &str = "https://fusion.app.adeelahmad.net";
/// A signature is good for this long (the most allowed is a day), and used again for half of it: Apple refuses a
/// sender that makes a new one each time.
const GOOD_FOR: u64 = 12 * 3600;

type Said = HashMap<(String, String), (u64, String)>;
static SIGNED: LazyLock<Mutex<Said>> = LazyLock::new(|| Mutex::new(HashMap::new()));

/// This Fusion's key.
#[derive(Clone)]
pub struct Key(SecretKey);

fn wrong(e: impl std::fmt::Display) -> String {
    format!("the key for phone notices can't be read ({FILE}): {e}")
}

impl Key {
    fn read(bytes: &[u8]) -> Result<Key, String> {
        let v: Value = serde_json::from_slice(bytes).map_err(wrong)?;
        let raw = B64
            .decode(v["private"].as_str().unwrap_or_default())
            .map_err(wrong)?;
        SecretKey::from_slice(&raw).map(Key).map_err(wrong)
    }

    /// The key, when there is one.
    pub fn there(home: &Path) -> Result<Option<Key>, String> {
        fusion_config::vault::read(home, FILE)
            .map_err(wrong)?
            .map(|b| Key::read(&b))
            .transpose()
    }

    /// The key, made if there's none yet.
    pub fn of(home: &Path) -> Result<Key, String> {
        static MAKING: Mutex<()> = Mutex::new(());
        let _one = MAKING.lock().unwrap_or_else(|e| e.into_inner());
        if let Some(k) = Key::there(home)? {
            return Ok(k);
        }
        let k = Key(SecretKey::try_generate().map_err(|e| e.to_string())?);
        let text = json!({"private": B64.encode(k.0.to_bytes())}).to_string();
        fusion_config::vault::write_or_disk(home, FILE, text.as_bytes())
            .map_err(|e| format!("the key for phone notices can't be kept: {e}"))?;
        Ok(k)
    }

    /// The public half, as a browser takes it (`applicationServerKey`).
    pub fn public(&self) -> String {
        B64.encode(
            self.0
                .public_key()
                .as_affine()
                .to_sec1_point(false)
                .as_bytes(),
        )
    }

    /// The `Authorization` header for a carrier (`https://web.push.apple.com`), at `now` (seconds since 1970).
    pub fn authorization(&self, carrier: &str, now: u64) -> String {
        let public = self.public();
        let which = (public.clone(), carrier.to_string());
        let mut signed = SIGNED.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((until, header)) = signed.get(&which)
            && now + GOOD_FOR / 2 < *until
            && *until <= now + GOOD_FOR
        {
            return header.clone();
        }
        let until = now + GOOD_FOR;
        let part = |v: Value| B64.encode(v.to_string());
        let said = format!(
            "{}.{}",
            part(json!({"typ": "JWT", "alg": "ES256"})),
            part(json!({"aud": carrier, "exp": until, "sub": CONTACT}))
        );
        let sig: Signature = SigningKey::from(&self.0).sign(said.as_bytes());
        let header = format!("vapid t={said}.{}, k={public}", B64.encode(sig.to_bytes()));
        signed.insert(which, (until, header.clone()));
        header
    }
}
