//! A plugin's secrets (RunPod's and AWS's keys, ADR-041) follow the home into the system's secret store (ADR-042):
//! a stand-in store here.

use fusion_plugins::home::{Home, SECRETS};

use crate::wat::scratch;

#[test]
fn plugin_secrets_move_into_the_secret_store_with_the_home() {
    fusion_config::vault::set_store(keyring_core::mock::Store::new().unwrap());
    let root = scratch("secrets-vault");
    let h = Home::new(&root);

    // a home on files: the secret is in plugin-secrets.json, owner-only
    h.set_secret("runpod", "api_key", Some("invented-key"))
        .unwrap();
    assert!(root.join(SECRETS).is_file());
    assert_eq!(h.secrets("runpod")["api_key"], "invented-key");

    // moved to the store: off the disk, still read
    let moved = fusion_config::vault::enable(&root).unwrap();
    assert!(moved.iter().any(|f| f == SECRETS), "{moved:?}");
    assert!(!root.join(SECRETS).exists());
    assert_eq!(h.secrets("runpod")["api_key"], "invented-key");

    // set and taken away in the store, never written to disk
    h.set_secret("aws", "secret_access_key", Some("invented-secret"))
        .unwrap();
    h.set_secret("runpod", "api_key", None).unwrap();
    assert!(!root.join(SECRETS).exists());
    assert_eq!(h.secrets("aws")["secret_access_key"], "invented-secret");
    assert!(h.secrets("runpod").get("api_key").is_none());

    // and back to files
    fusion_config::vault::disable(&root).unwrap();
    let text = std::fs::read_to_string(root.join(SECRETS)).unwrap();
    assert!(text.contains("invented-secret"), "{text}");
}
