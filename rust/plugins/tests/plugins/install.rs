//! Hooks as flows, and installing from an index: the checksum, the owner's approval (again only when an
//! update asks for more), the old version kept, uninstalling.

use std::io::Write;
use std::path::Path;

use fusion_plugins::install::{Outcome, available, install, install_zip, uninstall};
use fusion_plugins::{Home, Plugins};
use sha2::{Digest, Sha256};

use crate::wat::{answering, folder, scratch};

const V: &str = "2.17.0";

fn manifest(version: &str, hosts: &str) -> String {
    format!(
        "id: tagger\nversion: {version}\npermissions:\n  network: [{hosts}]\nnodes:\n  - {{id: tag, role: extract, wasm: tag.wasm}}\n\
         hooks:\n  - on: [resource.added]\n    when: {{op: kind, any: [image]}}\n    run: tag\n"
    )
}

/// A plugin zip (under a top folder, as a release would be).
fn zip_of(version: &str, hosts: &str) -> Vec<u8> {
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    let o = zip::write::SimpleFileOptions::default();
    z.start_file("tagger/plugin.yml", o).unwrap();
    z.write_all(manifest(version, hosts).as_bytes()).unwrap();
    z.start_file("tagger/tag.wasm", o).unwrap();
    z.write_all(&answering("{}")).unwrap();
    z.finish().unwrap();
    buf.into_inner()
}

fn sha(b: &[u8]) -> String {
    format!("{:x}", Sha256::digest(b))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn hooks_become_flows_that_are_off_until_turned_on() {
    let root = scratch("hooks");
    let home = Home::new(root.join("home"));
    folder(
        &home.plugins_dir(),
        "tagger",
        &manifest("0.1.0", ""),
        &[("tag.wasm", answering("{}"))],
    );
    let ps = Plugins::load(home.clone(), V);
    let flows = ps.flows();
    assert_eq!(flows.len(), 1);
    let f = &flows[0];
    assert_eq!(f.id, "plugin-tagger-1");
    assert!(!f.enabled);
    assert_eq!(f.nodes[0].step, "plugin.tagger.tag");
    assert!(f.nodes[0].when.is_some());
    // the engine takes it
    let mut cat = fusion_flow::Catalog::new();
    for s in ps.steps() {
        cat.register(s).unwrap();
    }
    let d = root.join("engine");
    std::fs::create_dir_all(&d).unwrap();
    let res = crate::common::FakeResources::new();
    let store = crate::common::FakeStore::new();
    let runner = fusion_flow::Runner::start(
        crate::common::config(&d, &res, &store),
        cat,
        crate::common::FakeHost::new(),
    )
    .unwrap();
    runner.put_flow(f.clone()).unwrap();
    home.set_hooks("tagger", true).unwrap();
    assert!(Plugins::load(home.clone(), V).flows()[0].enabled);

    // a hook running a node that isn't there, or on an event that isn't one: refused
    for bad in [
        "run: nope\n    on: [resource.added]",
        "run: tag\n    on: [made.created]",
    ] {
        let yml = format!(
            "id: bad\nnodes:\n  - {{id: tag, role: extract, wasm: tag.wasm}}\nhooks:\n  - {bad}\n"
        );
        let d = folder(&root, "bad", &yml, &[("tag.wasm", answering("{}"))]);
        let p = fusion_plugins::check(&d, V).unwrap_err();
        assert!(p.iter().any(|p| p.code == "hooks"), "{bad}: {p:?}");
    }
}

#[test]
fn installing_checks_asks_keeps_the_old_one_and_uninstalls() {
    let root = scratch("install");
    let home = Home::new(root.join("home"));
    let v1 = zip_of("0.1.0", "api.example.org");

    // a checksum that doesn't match: nothing installed
    let e = install_zip(&home, &v1, Some(&"0".repeat(64)), true, V).unwrap_err();
    assert!(e.contains("checksum"), "{e}");
    // a new plugin waits for the owner, showing what it asks for
    match install_zip(&home, &v1, Some(&sha(&v1)), false, V).unwrap() {
        Outcome::NeedsApproval { asks, before, .. } => {
            assert_eq!(asks["network"], serde_json::json!(["api.example.org"]));
            assert_eq!(asks["hooks"], serde_json::json!(["resource.added"]));
            assert!(before.is_none());
        }
        o => panic!("{o:?}"),
    }
    assert!(!home.plugins_dir().join("tagger").exists());
    assert!(matches!(
        install_zip(&home, &v1, Some(&sha(&v1)), true, V).unwrap(),
        Outcome::Installed {
            replaced: false,
            ..
        }
    ));
    assert_eq!(Plugins::load(home.clone(), V).loaded[0].version, "0.1.0");

    // an update asking for nothing more goes in at once; the old one is kept
    let v2 = zip_of("0.2.0", "api.example.org");
    assert!(matches!(
        install_zip(&home, &v2, Some(&sha(&v2)), false, V).unwrap(),
        Outcome::Installed { replaced: true, .. }
    ));
    assert!(home.plugins_dir().join(".prev/tagger/plugin.yml").is_file());
    // one asking for another host waits again
    let v3 = zip_of("0.3.0", "api.example.org, evil.example.net");
    assert!(matches!(
        install_zip(&home, &v3, Some(&sha(&v3)), false, V).unwrap(),
        Outcome::NeedsApproval {
            before: Some(_),
            ..
        }
    ));
    assert_eq!(Plugins::load(home.clone(), V).loaded[0].version, "0.2.0");

    // a zip leading out of its folder
    let mut buf = std::io::Cursor::new(Vec::new());
    let mut z = zip::ZipWriter::new(&mut buf);
    z.start_file("../evil.yml", zip::write::SimpleFileOptions::default())
        .unwrap();
    z.write_all(b"x").unwrap();
    z.finish().unwrap();
    let bad = buf.into_inner();
    assert!(
        install_zip(&home, &bad, None, true, V)
            .unwrap_err()
            .contains("leads out")
    );
    assert!(!root.join("home/plugins/evil.yml").exists());

    let gone = uninstall(&home, "tagger").unwrap();
    assert!(gone.starts_with(home.plugins_dir().join(".trash")));
    assert!(Plugins::load(home.clone(), V).loaded.is_empty());
    assert!(uninstall(&home, "../x").is_err());
}

#[test]
fn installing_from_an_index() {
    let root = scratch("index");
    let src = root.join("source");
    std::fs::create_dir_all(&src).unwrap();
    let v1 = zip_of("0.1.0", "");
    let v2 = zip_of("0.2.0", "");
    std::fs::write(src.join("tagger-0.1.0.zip"), &v1).unwrap();
    std::fs::write(src.join("tagger-0.2.0.zip"), &v2).unwrap();
    std::fs::write(
        src.join("index.yml"),
        format!(
            "- id: tagger\n  name: Tagger\n  version: 0.1.0\n  path: tagger-0.1.0.zip\n  sha256: {}\n\
             - id: tagger\n  name: Tagger\n  version: 0.2.0\n  path: tagger-0.2.0.zip\n  sha256: {}\n",
            sha(&v1),
            sha(&v2)
        ),
    )
    .unwrap();
    let home = Home::new(root.join("home"));
    let mut c = home.config().unwrap();
    c.sources = vec![
        src.to_string_lossy().into_owned(),
        root.join("nowhere").to_string_lossy().into_owned(),
    ];
    home.save(&c).unwrap();
    let (entries, failed) = available(&home);
    assert_eq!(entries.len(), 2);
    assert_eq!(failed.len(), 1);
    assert!(Path::new(&entries[0].path).is_file());
    match install(&home, "tagger", true, V).unwrap() {
        Outcome::Installed { plugin, .. } => assert_eq!(plugin.version, "0.2.0"),
        o => panic!("{o:?}"),
    }
    assert!(
        install(&home, "other", true, V)
            .unwrap_err()
            .contains("no source offers")
    );
}
