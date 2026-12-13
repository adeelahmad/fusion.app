//! Certificates read and written as nebula does. The fixtures were made by `nebula-cert` v1.12.0 built from its
//! source (invented names; the keys were thrown away): each is read, its signature checked against its CA, its
//! fingerprint matched to `nebula-cert print -json`, and written back to the very same bytes.

use fusion_mesh::cert::{self, Certificate, Details, Prefix, Version};
use serde_json::Value;

fn fixture(name: &str) -> String {
    std::fs::read_to_string(format!(
        "{}/tests/fixtures/{name}",
        env!("CARGO_MANIFEST_DIR")
    ))
    .unwrap()
}

fn printed(name: &str) -> Value {
    let v: Value = serde_json::from_str(&fixture(name)).unwrap();
    v[0].clone()
}

fn one(name: &str) -> Certificate {
    let mut all = Certificate::from_pem_all(&fixture(name)).unwrap();
    assert_eq!(all.len(), 1);
    all.remove(0)
}

#[test]
fn nebula_certs_are_read_checked_and_written_back_the_same() {
    for v in ["v1", "v2"] {
        let ca = one(&format!("ca-{v}.crt"));
        let host = one(&format!("host-{v}.crt"));
        let ca_json = printed(&format!("ca-{v}.json"));
        let host_json = printed(&format!("host-{v}.json"));

        assert!(ca.details.is_ca);
        assert!(
            ca.check_signature(&ca.public_key),
            "{v}: the CA signed itself"
        );
        assert!(
            host.check_signature(&ca.public_key),
            "{v}: the CA signed the host"
        );
        assert!(!host.check_signature(&host.public_key));
        assert_eq!(
            ca.fingerprint().unwrap(),
            ca_json["fingerprint"].as_str().unwrap()
        );
        assert_eq!(
            host.fingerprint().unwrap(),
            host_json["fingerprint"].as_str().unwrap()
        );
        assert_eq!(host.details.issuer, ca.fingerprint().unwrap());
        assert_eq!(host.details.name, "invented-laptop");
        assert_eq!(host.details.groups, ["fusion-device", "laptop"]);
        assert_eq!(
            host.details.networks,
            [Prefix::parse("10.73.0.5/16").unwrap()]
        );
        assert_eq!(
            hex::encode(&host.public_key),
            host_json["publicKey"]
                .as_str()
                .unwrap_or_else(|| host_json["details"]["publicKey"].as_str().unwrap())
        );
        // written back byte for byte
        assert_eq!(host.to_pem().unwrap(), fixture(&format!("host-{v}.crt")));
        assert_eq!(ca.to_pem().unwrap(), fixture(&format!("ca-{v}.crt")));
    }
}

#[test]
fn a_changed_certificate_fails_its_signature() {
    for v in ["v1", "v2"] {
        let ca = one(&format!("ca-{v}.crt"));
        let host = one(&format!("host-{v}.crt"));
        let mut b = host.marshal().unwrap();
        let at = b.windows(8).position(|w| w == b"invented").unwrap();
        b[at] = b'X';
        let version = if v == "v1" { Version::V1 } else { Version::V2 };
        let changed = Certificate::unmarshal(version, &b).unwrap();
        assert_eq!(changed.details.name, "Xnvented-laptop");
        assert!(!changed.check_signature(&ca.public_key), "{v}");
    }
}

fn details(name: &str, ca: bool, net: &str) -> Details {
    Details {
        name: name.into(),
        networks: vec![Prefix::parse(net).unwrap()],
        unsafe_networks: vec![],
        groups: if ca {
            vec![]
        } else {
            vec!["fusion-device".into(), "phone".into()]
        },
        is_ca: ca,
        not_before: 1_800_000_000,
        not_after: 1_900_000_000,
        issuer: String::new(),
    }
}

#[test]
fn fusion_signs_both_versions_and_reads_them_back() {
    let key = cert::ed25519_key().unwrap();
    let public = key.verifying_key().to_bytes();
    let (_, host_key) = cert::x25519_keypair().unwrap();
    for v in [Version::V1, Version::V2] {
        let ca = Certificate::sign(
            v,
            details("Fusion mesh test", true, "10.73.0.0/16"),
            &public,
            None,
            &key,
        )
        .unwrap();
        let host = Certificate::sign(
            v,
            details("My phone", false, "10.73.0.2/16"),
            &host_key,
            Some(&ca),
            &key,
        )
        .unwrap();
        assert!(host.check_signature(&public));
        assert_eq!(host.details.issuer, ca.fingerprint().unwrap());
        let back = Certificate::from_pem_all(&format!(
            "{}{}",
            host.to_pem().unwrap(),
            ca.to_pem().unwrap()
        ))
        .unwrap();
        assert_eq!(back.len(), 2);
        assert_eq!(back[0].fingerprint().unwrap(), host.fingerprint().unwrap());
        assert!(back[0].check_signature(&public));
        assert!(back[1].details.is_ca);
    }
}

#[test]
fn the_ca_keeps_hosts_inside_its_limits() {
    let key = cert::ed25519_key().unwrap();
    let public = key.verifying_key().to_bytes();
    let (_, host_key) = cert::x25519_keypair().unwrap();
    let ca = Certificate::sign(
        Version::V2,
        details("ca", true, "10.73.0.0/16"),
        &public,
        None,
        &key,
    )
    .unwrap();
    let outside = Certificate::sign(
        Version::V2,
        details("x", false, "10.74.0.2/16"),
        &host_key,
        Some(&ca),
        &key,
    );
    assert!(outside.unwrap_err().0.contains("network"));
    let mut late = details("x", false, "10.73.0.2/16");
    late.not_after = 2_000_000_000;
    assert!(
        Certificate::sign(Version::V2, late, &host_key, Some(&ca), &key)
            .unwrap_err()
            .0
            .contains("outlive")
    );
    let other = cert::ed25519_key().unwrap();
    assert!(
        Certificate::sign(
            Version::V2,
            details("x", false, "10.73.0.2/16"),
            &host_key,
            Some(&ca),
            &other
        )
        .is_err()
    );
    let ipv6 = details("x", false, "fd00::2/64");
    assert!(Certificate::sign(Version::V1, ipv6, &host_key, None, &key).is_err());
}

#[test]
fn public_keys_are_taken_as_pasted() {
    let (_, public) = cert::x25519_keypair().unwrap();
    let pem = cert::pem(cert::X25519_PUBLIC_BANNER, &public);
    assert_eq!(cert::parse_host_public_key(&pem).unwrap(), public);
    assert_eq!(
        cert::parse_host_public_key(&hex::encode(public)).unwrap(),
        public
    );
    let private = cert::pem(cert::X25519_PRIVATE_BANNER, &public);
    assert!(
        cert::parse_host_public_key(&private)
            .unwrap_err()
            .0
            .contains("never its private key")
    );
    assert!(cert::parse_host_public_key("hello").is_err());
}

#[test]
fn ca_keys_round_trip_as_nebula_cert_keeps_them() {
    let k = cert::ed25519_key().unwrap();
    let pem = cert::ed25519_key_pem(&k);
    assert!(pem.starts_with("-----BEGIN NEBULA ED25519 PRIVATE KEY-----\n"));
    assert_eq!(
        cert::ed25519_key_from_pem(&pem).unwrap().to_bytes(),
        k.to_bytes()
    );
}
