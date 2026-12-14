//! Plugin folders read and checked.

use fusion_flow::Role;
use fusion_flow::manifest::template;
use fusion_plugins::folder::in_range;
use fusion_plugins::{Home, Plugins, check};

use crate::wat::{answering, folder, scratch};

const V: &str = "2.17.0";

#[test]
fn every_starter_template_checks_once_its_module_is_there() {
    let root = scratch("templates");
    for role in Role::ALL {
        let id = format!("t-{role}");
        let files = template(&id, role);
        let d = root.join(&id);
        std::fs::create_dir_all(&d).unwrap();
        for (name, text) in &files {
            std::fs::write(d.join(name), text).unwrap();
        }
        // without its module it's refused, saying so
        let p = check(&d, V).unwrap_err();
        assert!(p.iter().any(|p| p.code == "wasm"), "{role}: {p:?}");
        let node = check_node(&files);
        std::fs::write(d.join(format!("{node}.wasm")), answering("{}")).unwrap();
        let p = check(&d, V).unwrap_or_else(|p| panic!("{role}: {p:?}"));
        assert_eq!(p.nodes[0].role, role);
        assert_eq!(p.specs()[0].kind, format!("plugin.{id}.{node}"));
    }
}

fn check_node(files: &[(String, String)]) -> String {
    let yml = &files.iter().find(|(n, _)| n == "plugin.yml").unwrap().1;
    let line = yml.lines().find(|l| l.starts_with("  - id: ")).unwrap();
    serde_json::from_str(line.trim_start_matches("  - id: ")).unwrap()
}

const GOOD: &str = r#"
id: labels
name: Labels
version: 0.1.0
fusion: ">=2.17, <3"
description: Labels for pictures.
settings:
  greeting: {type: string, default: Hello, label: Greeting}
  api_key: {type: secret, label: API key}
  size: {type: choice, choices: [small, large], default: small}
permissions:
  network: [api.example.org]
nodes:
  - id: tag
    role: extract
    wasm: tag.wasm
    inputs: {image: Image}
    outputs:
      tags: {type: Tags, doc: what it saw}
    class: cpu
    timeout_s: 30
"#;

#[test]
fn a_manifest_in_plain_yaml_reads_with_ports_as_maps() {
    let root = scratch("good");
    let d = folder(&root, "labels", GOOD, &[("tag.wasm", answering("{}"))]);
    let p = check(&d, V).unwrap();
    assert_eq!(p.id, "labels");
    assert_eq!(p.permissions.network, vec!["api.example.org"]);
    let spec = &p.specs()[0];
    assert_eq!(spec.kind, "plugin.labels.tag");
    assert_eq!(spec.inputs[0].name, "image");
    assert_eq!(spec.outputs[0].name, "tags");
    assert_eq!(spec.group, "plugins/extract");
    assert_eq!(p.secrets(), vec!["api_key"]);
    assert_eq!(p.defaults()["greeting"], "Hello");
    assert!(!p.defaults().contains_key("api_key"));
    // too old a Fusion
    let e = check(&d, "2.16.9").unwrap_err();
    assert!(e[0].message.contains("needs Fusion"), "{e:?}");
}

#[test]
fn what_is_refused() {
    let root = scratch("refused");
    let cases = [
        ("tag.wasm", "wasm: ../tag.wasm", "isn't a path inside"),
        ("tag.wasm", "wasm: /etc/tag.wasm", "isn't a path inside"),
        (
            "other.wasm",
            "wasm: tag.wasm",
            "isn't in the plugin's folder",
        ),
        (
            "tag.wasm",
            "wasm: tag.wasm\n    exec: [\"{dir}/tag\"]",
            "not both",
        ),
        ("tag.wasm", "role: query", "a node needs something to run"),
    ];
    for (i, (file, line, says)) in cases.iter().enumerate() {
        let yml = format!("id: p{i}\nnodes:\n  - id: tag\n    role: extract\n    {line}\n");
        let yml = if line.starts_with("role:") {
            format!("id: p{i}\nnodes:\n  - id: tag\n    {line}\n")
        } else {
            yml
        };
        let d = folder(&root, &format!("p{i}"), &yml, &[(file, answering("{}"))]);
        let p = check(&d, V).unwrap_err();
        assert!(p.iter().any(|p| p.message.contains(says)), "{line}: {p:?}");
    }
    // not a module
    let d = folder(
        &root,
        "text",
        "id: text\nnodes:\n  - {id: a, role: extract, wasm: a.wasm}\n",
        &[("a.wasm", b"hello".to_vec())],
    );
    assert!(
        check(&d, V).unwrap_err()[0]
            .message
            .contains("isn't a WebAssembly module")
    );
    // a secret with a default, a choice without choices, an unknown type, two nodes of one id
    let d = folder(
        &root,
        "settings",
        "id: settings\nsettings:\n  k: {type: secret, default: x}\n  c: {type: choice}\n  t: {type: colour}\n\
         nodes:\n  - {id: a, role: extract, wasm: a.wasm}\n  - {id: a, role: extract, wasm: a.wasm}\n",
        &[("a.wasm", answering("{}"))],
    );
    let codes: Vec<String> = check(&d, V)
        .unwrap_err()
        .into_iter()
        .map(|p| p.code)
        .collect();
    for c in ["default", "choices", "type", "id"] {
        assert!(codes.iter().any(|x| x == c), "{c}: {codes:?}");
    }
    // a link leading out of the folder
    #[cfg(unix)]
    {
        let outside = root.join("outside.wasm");
        std::fs::write(&outside, answering("{}")).unwrap();
        let d = folder(
            &root,
            "linked",
            "id: linked\nnodes:\n  - {id: a, role: extract, wasm: a.wasm}\n",
            &[],
        );
        std::os::unix::fs::symlink(&outside, d.join("a.wasm")).unwrap();
        assert!(check(&d, V).unwrap_err()[0].message.contains("leads out"));
    }
}

#[test]
fn version_ranges() {
    assert_eq!(in_range("2.17.0", ">=2.17"), Ok(true));
    assert_eq!(in_range("2.17.0", ">=2.17, <3"), Ok(true));
    assert_eq!(in_range("3.0", ">=2.17, <3"), Ok(false));
    assert_eq!(in_range("2.17.0", "2.18"), Ok(false));
    assert_eq!(in_range("2.17.0", "=2.17"), Ok(true));
    assert!(in_range("2.17.0", ">=two").is_err());
}

#[test]
fn a_home_finds_its_plugins_and_its_links_and_refuses_a_taken_id() {
    let root = scratch("home");
    let home = Home::new(root.join("home"));
    folder(
        &home.plugins_dir(),
        "labels",
        GOOD,
        &[("tag.wasm", answering("{}"))],
    );
    folder(&home.plugins_dir(), ".trash", "id: x", &[]);
    folder(
        &home.plugins_dir(),
        "broken",
        "id: broken\nnodes: []\n",
        &[],
    );
    let elsewhere = folder(
        &root,
        "dev",
        "id: dev\nnodes:\n  - {id: a, role: meta, wasm: a.wasm}\n",
        &[("a.wasm", answering("{}"))],
    );
    let again = folder(&root, "again", GOOD, &[("tag.wasm", answering("{}"))]);
    home.link(&elsewhere, V).unwrap();
    home.link(&again, V).unwrap();
    assert!(home.link(&root.join("nowhere"), V).is_err());

    let ps = Plugins::load(home.clone(), V);
    let ids: Vec<&str> = ps.loaded.iter().map(|p| p.id.as_str()).collect();
    assert_eq!(ids, vec!["labels", "dev"]);
    let why: Vec<&str> = ps.refused.iter().map(|(_, w)| w.as_str()).collect();
    assert!(why.iter().any(|w| w.contains("no nodes")), "{why:?}");
    assert!(why.iter().any(|w| w.contains("is taken")), "{why:?}");
    assert_eq!(ps.steps().len(), 2);
    let d = ps.describe();
    assert_eq!(d["plugins"][0]["nodes"][0]["runs"], "wasm");
    assert_eq!(d["plugins"][0]["programs_allowed"], false);

    assert!(home.unlink("dev", V).unwrap());
    assert_eq!(Plugins::load(home, V).loaded.len(), 1);
}

#[test]
fn built_in_plugins_unpack_once_and_give_way_to_your_own_copy() {
    let root = scratch("bundled");
    let home = Home::new(root.join("home"));
    let wasm = answering("{}");
    let files: Vec<(&str, &[u8])> = vec![("plugin.yml", GOOD.as_bytes()), ("tag.wasm", &wasm)];

    // first start: written; next start: the same files, left alone
    assert_eq!(
        fusion_plugins::unpack_bundled(&home, ("labels", &files)),
        Ok(true)
    );
    assert_eq!(
        fusion_plugins::unpack_bundled(&home, ("labels", &files)),
        Ok(false)
    );
    let ps = Plugins::load(home.clone(), V);
    assert_eq!(ps.loaded.len(), 1);
    assert_eq!(ps.loaded[0].id, "labels");
    assert!(ps.loaded[0].dir.starts_with(home.bundled_dir()));
    assert!(ps.refused.is_empty(), "{:?}", ps.refused);

    // a newer Fusion's copy replaces it
    let newer = GOOD.replace("version: 0.1.0", "version: 0.2.0");
    let files2: Vec<(&str, &[u8])> = vec![("plugin.yml", newer.as_bytes()), ("tag.wasm", &wasm)];
    assert_eq!(
        fusion_plugins::unpack_bundled(&home, ("labels", &files2)),
        Ok(true)
    );
    assert_eq!(Plugins::load(home.clone(), V).loaded[0].version, "0.2.0");

    // your own copy (linked) wins, and the built-in one isn't reported as refused
    let mine = folder(&root, "mine", GOOD, &[("tag.wasm", answering("{}"))]);
    home.link(&mine, V).unwrap();
    let ps = Plugins::load(home.clone(), V);
    assert_eq!(ps.loaded.len(), 1);
    assert_eq!(ps.loaded[0].version, "0.1.0");
    assert!(ps.refused.is_empty(), "{:?}", ps.refused);

    // names with paths in them are refused
    let bad: Vec<(&str, &[u8])> = vec![("../x", b"")];
    assert!(fusion_plugins::unpack_bundled(&home, ("labels", &bad)).is_err());
    assert!(fusion_plugins::unpack_bundled(&home, ("../up", &files)).is_err());
}
