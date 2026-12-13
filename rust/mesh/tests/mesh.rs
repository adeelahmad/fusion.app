//! The mesh in a scratch home: the CA made on first use, devices signed, revoked and restored, Fusion machines
//! renewed, and (when `FUSION_NEBULA_BIN` names a folder holding `nebula` and `nebula-cert` built from nebula's
//! source) the real nebula accepting what Fusion signed and the config it wrote.

use std::path::Path;

use fusion_mesh::api;
use fusion_mesh::cert::Certificate;
use fusion_mesh::mesh::{self, THIS};
use serde_json::{Value, json};

const NOW: i64 = 1_800_000_000;
const DAY: i64 = 86_400;

fn home() -> tempfile::TempDir {
    let base =
        std::env::var("TMPDIR").unwrap_or_else(|_| std::env::temp_dir().display().to_string());
    std::fs::create_dir_all(&base).unwrap();
    tempfile::tempdir_in(base).unwrap()
}

fn call(
    home: &Path,
    route: &str,
    id: Option<&str>,
    body: Value,
    now: i64,
) -> Result<Value, mesh::Problem> {
    let method = route.split(' ').next().unwrap();
    api::answer(home, route, &api::request(method, id, &body), now)
}

#[test]
fn nothing_is_made_until_the_mesh_is_used() {
    let h = home();
    let s = call(h.path(), "GET /api/mesh", None, Value::Null, NOW).unwrap();
    assert_eq!(s["enabled"], json!(false));
    assert!(s["ca"].is_null());
    assert!(!h.path().join("mesh.json").exists());
    assert!(!h.path().join("mesh-ca.key").exists());
}

#[test]
fn a_phone_joins_is_revoked_and_restored() {
    let h = home();
    let s = call(
        h.path(),
        "PUT /api/mesh",
        None,
        json!({"enabled": true, "public_addresses": ["home.example.net:4242"]}),
        NOW,
    )
    .unwrap();
    assert_eq!(s["enabled"], json!(true));
    assert_eq!(s["devices"][0]["id"], json!(THIS));
    assert_eq!(s["devices"][0]["address"], json!("10.73.0.1"));
    assert_eq!(s["devices"][0]["days_left"], json!(30));
    assert!(
        s["ca"]["name"]
            .as_str()
            .unwrap()
            .starts_with("Fusion mesh ")
    );

    let (_, public) = fusion_mesh::cert::x25519_keypair().unwrap();
    let pem = fusion_mesh::cert::pem(fusion_mesh::cert::X25519_PUBLIC_BANNER, &public);
    let j = call(
        h.path(),
        "POST /api/mesh/devices",
        None,
        json!({"name": "My phone", "kind": "phone", "public_key": pem}),
        NOW,
    )
    .unwrap();
    assert_eq!(j["device"]["id"], json!("my-phone"));
    assert_eq!(j["device"]["address"], json!("10.73.0.2"));
    assert_eq!(j["device"]["days_left"], json!(365));
    assert!(
        j.get("private_key_pem").is_none(),
        "the phone made its own key"
    );
    assert!(j["cert_qr"].as_str().unwrap().contains("<svg"));
    assert_eq!(j["lighthouse"]["reach"], json!(["home.example.net:4242"]));
    let certs = Certificate::from_pem_all(j["cert_pem"].as_str().unwrap()).unwrap();
    let cas = Certificate::from_pem_all(j["ca_pem"].as_str().unwrap()).unwrap();
    assert_eq!(certs.len(), 2);
    for (c, ca) in certs.iter().zip(&cas) {
        assert_eq!(c.version, ca.version);
        assert!(c.check_signature(&ca.public_key));
        assert_eq!(c.public_key, public);
        assert_eq!(c.details.groups, ["fusion-device", "phone"]);
    }
    // the same key can't join twice
    assert!(
        call(
            h.path(),
            "POST /api/mesh/devices",
            None,
            json!({"name": "Again", "public_key": pem}),
            NOW
        )
        .is_err()
    );

    let fps = j["device"]["fingerprints"].clone();
    let r = call(
        h.path(),
        "PUT /api/mesh/devices/{id}",
        Some("my-phone"),
        json!({"revoked": true}),
        NOW,
    )
    .unwrap();
    assert_eq!(r["device"]["revoked"], json!(NOW));
    let s = call(h.path(), "GET /api/mesh", None, Value::Null, NOW).unwrap();
    assert_eq!(s["blocklist"].as_array().unwrap().len(), 2);
    for f in fps.as_array().unwrap() {
        assert!(s["blocklist"].as_array().unwrap().contains(f));
    }
    assert!(r["config"].as_str().unwrap().contains("blocklist:\n"));
    // removing waits for the certificate to expire
    assert!(
        call(
            h.path(),
            "DELETE /api/mesh/devices/{id}",
            Some("my-phone"),
            Value::Null,
            NOW
        )
        .is_err()
    );
    // undo
    call(
        h.path(),
        "PUT /api/mesh/devices/{id}",
        Some("my-phone"),
        json!({"revoked": false}),
        NOW,
    )
    .unwrap();
    let s = call(h.path(), "GET /api/mesh", None, Value::Null, NOW).unwrap();
    assert_eq!(s["blocklist"], json!([]));
    // this machine can't revoke itself
    assert!(
        call(
            h.path(),
            "PUT /api/mesh/devices/{id}",
            Some(THIS),
            json!({"revoked": true}),
            NOW
        )
        .is_err()
    );
}

#[test]
fn a_laptop_without_a_key_gets_one_shown_once() {
    let h = home();
    let j = call(
        h.path(),
        "POST /api/mesh/devices",
        None,
        json!({"name": "Work laptop", "kind": "laptop"}),
        NOW,
    )
    .unwrap();
    let key = j["private_key_pem"].as_str().unwrap();
    assert!(key.starts_with("-----BEGIN NEBULA X25519 PRIVATE KEY-----"));
    assert!(
        j["config"]
            .as_str()
            .unwrap()
            .contains("NEBULA X25519 PRIVATE KEY")
    );
    // the CA was made on first use, and the key isn't kept
    let again = call(
        h.path(),
        "GET /api/mesh/devices/{id}",
        Some("work-laptop"),
        Value::Null,
        NOW,
    )
    .unwrap();
    assert!(again.get("private_key_pem").is_none());
    assert!(again["config"].as_str().unwrap().contains("key: host.key"));
    let kept = std::fs::read_to_string(h.path().join("mesh.json")).unwrap();
    assert!(!kept.contains("PRIVATE KEY"));
    assert!(!kept.contains(&key[45..80]));
}

#[test]
fn fusion_machines_are_renewed_with_a_third_of_their_life_left() {
    let h = home();
    mesh::enable(h.path(), true, NOW).unwrap();
    let before = mesh::load(h.path()).unwrap().device(THIS).unwrap().clone();
    assert!(
        mesh::renew_due(h.path(), NOW + 15 * DAY)
            .unwrap()
            .is_empty()
    );
    assert_eq!(mesh::renew_due(h.path(), NOW + 21 * DAY).unwrap(), [THIS]);
    let after = mesh::load(h.path()).unwrap().device(THIS).unwrap().clone();
    assert_eq!(after.certs.not_after, NOW + 21 * DAY + 30 * DAY);
    assert_eq!(
        after.fingerprints.len(),
        4,
        "old and new certificates both remembered"
    );
    assert_eq!(after.public_key, before.public_key);
}

#[test]
fn the_network_is_fixed_once_signed_and_reset_needs_it_off() {
    let h = home();
    call(
        h.path(),
        "PUT /api/mesh",
        None,
        json!({"network": "10.99.0.0/24"}),
        NOW,
    )
    .unwrap();
    assert!(
        call(
            h.path(),
            "PUT /api/mesh",
            None,
            json!({"network": "fd00::/64"}),
            NOW
        )
        .is_err()
    );
    let s = call(
        h.path(),
        "PUT /api/mesh",
        None,
        json!({"enabled": true}),
        NOW,
    )
    .unwrap();
    assert_eq!(s["devices"][0]["address"], json!("10.99.0.1"));
    assert!(
        call(
            h.path(),
            "PUT /api/mesh",
            None,
            json!({"network": "10.98.0.0/24"}),
            NOW
        )
        .is_err()
    );
    assert!(call(h.path(), "POST /api/mesh/reset", None, Value::Null, NOW).is_err());
    call(
        h.path(),
        "PUT /api/mesh",
        None,
        json!({"enabled": false}),
        NOW,
    )
    .unwrap();
    call(h.path(), "POST /api/mesh/reset", None, Value::Null, NOW).unwrap();
    assert!(!h.path().join("mesh.json").exists());
    assert!(!h.path().join("mesh-ca.key").exists());
}

/// The real nebula, built from its source, accepts Fusion's certificates and configs.
#[test]
fn real_nebula_accepts_what_fusion_signed() {
    let Ok(bin) = std::env::var("FUSION_NEBULA_BIN") else {
        eprintln!("FUSION_NEBULA_BIN isn't set: the check against the real nebula is skipped");
        return;
    };
    let bin = Path::new(&bin);
    let h = home();
    let now = api::now();
    call(
        h.path(),
        "PUT /api/mesh",
        None,
        json!({"enabled": true, "public_addresses": ["192.0.2.10:4242"]}),
        now,
    )
    .unwrap();
    let j = call(
        h.path(),
        "POST /api/mesh/devices",
        None,
        json!({"name": "Test laptop", "kind": "laptop"}),
        now,
    )
    .unwrap();
    let dir = h.path().join("nebula");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("ca.crt"), j["ca_pem"].as_str().unwrap()).unwrap();
    // each version on its own, as nebula-cert verifies one certificate
    let certs = Certificate::from_pem_all(j["cert_pem"].as_str().unwrap()).unwrap();
    for c in &certs {
        let f = dir.join(format!("host-v{}.crt", c.version as u8));
        std::fs::write(&f, c.to_pem().unwrap()).unwrap();
        let out = std::process::Command::new(bin.join("nebula-cert"))
            .args(["verify", "-ca"])
            .arg(dir.join("ca.crt"))
            .arg("-crt")
            .arg(&f)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "nebula-cert verify: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let out = std::process::Command::new(bin.join("nebula-cert"))
            .args(["print", "-json", "-path"])
            .arg(&f)
            .output()
            .unwrap();
        let printed: Value = serde_json::from_slice(&out.stdout).unwrap();
        assert_eq!(
            printed[0]["fingerprint"].as_str().unwrap(),
            c.fingerprint().unwrap()
        );
    }
    // the laptop's config, and this machine's as the lighthouse, pass `nebula -test`
    let s = mesh::load(h.path()).unwrap();
    let laptop = s.device("test-laptop").unwrap();
    let this = s.device(THIS).unwrap();
    let this_key = mesh::this_private_key(h.path()).unwrap().unwrap();
    let configs = [
        ("laptop.yml", j["config"].as_str().unwrap().to_string()),
        (
            "lighthouse.yml",
            fusion_mesh::enroll::nebula_config(&s, this, Some(&this_key), None).unwrap(),
        ),
    ];
    let _ = laptop;
    for (name, text) in configs {
        let f = dir.join(name);
        std::fs::write(&f, text).unwrap();
        let out = std::process::Command::new(bin.join("nebula"))
            .arg("-test")
            .arg("-config")
            .arg(&f)
            .output()
            .unwrap();
        assert!(
            out.status.success(),
            "nebula -test {name}: {}{}",
            String::from_utf8_lossy(&out.stdout),
            String::from_utf8_lossy(&out.stderr)
        );
    }
}
