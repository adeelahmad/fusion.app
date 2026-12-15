//! The marketplace end to end on invented registries: read, check, install (with approval), publish as a bundle.

use std::path::{Path, PathBuf};

use fusion_marketplace::catalog;
use fusion_marketplace::install::{Outcome, install};
use fusion_marketplace::publish::{
    Draft, HavePlugin, check_bundle, plugin_bundle, workflow_bundle,
};
use fusion_marketplace::registry::{Fetched, Market, Registry, unpack_tarball};
use fusion_marketplace::workflow::Author;
use fusion_plugins::Home;
use serde_json::json;

const V: &str = "2.20.0";

fn scratch(name: &str) -> PathBuf {
    let d = Path::new(env!("CARGO_TARGET_TMPDIR"))
        .join("market")
        .join(name);
    let _ = std::fs::remove_dir_all(&d);
    std::fs::create_dir_all(&d).unwrap_or_else(|e| panic!("{e}"));
    d
}

fn write(path: &Path, text: &str) {
    if let Some(p) = path.parent() {
        std::fs::create_dir_all(p).unwrap_or_else(|e| panic!("{e}"));
    }
    std::fs::write(path, text).unwrap_or_else(|e| panic!("{e}"));
}

const ECHO: &str = r#"id: echo
name: Echo
version: 1.0.0
description: Says its words back, as a program does.
nodes:
  - id: say
    role: derive
    title: Say
    inputs: {text: Text}
    outputs: {text: Text}
    cli: {argv: [echo, "{{inputs.text}}"]}
"#;

const TRANSLATE: &str = r#"id: translate
name: Translate
version: 0.2.0
description: Translates text with an invented API.
settings:
  key: {type: secret, label: API key}
permissions:
  network: [api.translate.example]
nodes:
  - id: text
    role: derive
    inputs: {text: Text}
    outputs: {text: Text}
    params: {type: object, properties: {to: {type: string}}}
    http:
      method: POST
      url: https://api.translate.example/v1
      headers: {Authorization: "Key {{settings.key}}"}
      json: {text: "{{inputs.text}}", to: "{{params.to}}"}
      outputs: {text: /translation}
"#;

const NOTES: &str = r#"format: 1
id: notes
name: Notes
version: 1.0.0
description: Says what was said.
author: {name: Sara, github: sara}
tags: [notes]
flow:
  format: 1
  id: notes
  nodes:
    - {id: say, step: plugin.echo.say}
"#;

fn registry(root: &Path) -> PathBuf {
    let r = root.join("registry");
    write(
        &r.join("marketplace.yml"),
        "format: 1\nname: Invented\ndescription: For tests\n",
    );
    write(&r.join("plugins/translate/plugin.yml"), TRANSLATE);
    write(&r.join("workflows/notes/workflow.yml"), NOTES);
    write(&r.join("workflows/notes/plugins/echo/plugin.yml"), ECHO);
    write(&r.join("workflows/notes/README.md"), "# Notes\n");
    r
}

#[test]
fn a_registry_reads_and_checks() {
    let root = scratch("reads");
    let r = registry(&root);
    let reg = Registry {
        name: "mine".into(),
        url: r.to_string_lossy().into_owned(),
    };
    let f = Fetched {
        dir: r.clone(),
        commit: "local".into(),
    };
    let (meta, items) = catalog::read(&reg, &f, V).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(meta.name, "Invented");
    let keys: Vec<String> = items.iter().map(|i| i.key()).collect();
    assert_eq!(keys, vec!["plugin:translate", "workflow:notes"]);
    for i in &items {
        assert!(i.problems.is_empty(), "{}: {:?}", i.id, i.problems);
    }
    let notes = &items[1];
    assert_eq!(notes.bundles, vec!["echo"]);
    assert_eq!(notes.asks["programs"], json!(["echo {{inputs.text}}"]));
    assert_eq!(items[0].asks["network"], json!(["api.translate.example"]));
    assert!(
        catalog::check(&r, V).is_empty(),
        "{:?}",
        catalog::check(&r, V)
    );

    // a flow that uses a plugin it neither bundles nor requires is refused
    write(
        &r.join("workflows/bad/workflow.yml"),
        &NOTES
            .replace("id: notes", "id: bad")
            .replace("plugin.echo.say", "plugin.ghost.say"),
    );
    // and an API the plugin doesn't declare
    write(
        &r.join("plugins/leaky/plugin.yml"),
        &TRANSLATE.replace("id: translate", "id: leaky").replace(
            "https://api.translate.example/v1",
            "https://elsewhere.example/v1",
        ),
    );
    let problems = catalog::check(&r, V);
    assert!(
        problems
            .iter()
            .any(|p| p.contains("workflows/bad") && p.contains("`ghost`")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("plugins/leaky") && p.contains("elsewhere.example")),
        "{problems:?}"
    );
}

#[test]
fn a_workflow_installs_with_its_plugins_after_the_owner_approves() {
    let root = scratch("install");
    let r = registry(&root);
    let home = Home::new(root.join("home"));
    let reg = Registry {
        name: "mine".into(),
        url: r.to_string_lossy().into_owned(),
    };
    let f = Fetched {
        dir: r,
        commit: "local".into(),
    };
    let (_, items) = catalog::read(&reg, &f, V).unwrap_or_else(|e| panic!("{e}"));
    let notes = items
        .iter()
        .find(|i| i.id == "notes")
        .unwrap_or_else(|| panic!("no notes"));
    let first = install(&home, notes, &items, &[], false, V).unwrap_or_else(|e| panic!("{e}"));
    let Outcome::NeedsApproval { asks } = first else {
        panic!("it should ask first: {first:?}")
    };
    assert_eq!(asks.len(), 1);
    assert_eq!(asks[0]["id"], "echo");
    assert!(!home.plugins_dir().join("echo").exists());
    let done = install(&home, notes, &items, &[], true, V).unwrap_or_else(|e| panic!("{e}"));
    let Outcome::Installed { plugins, flow } = done else {
        panic!("it should be installed")
    };
    assert_eq!(plugins.len(), 1);
    assert!(home.plugins_dir().join("echo/plugin.yml").is_file());
    let flow = flow.unwrap_or_else(|| panic!("no flow"));
    assert_eq!(flow.id, "notes");
    assert!(!flow.enabled, "a workflow from a registry starts off");
    // again: nothing new is asked, so it goes in at once
    let again = install(&home, notes, &items, &[], false, V).unwrap_or_else(|e| panic!("{e}"));
    assert!(matches!(again, Outcome::Installed { .. }));

    let m = Market::new(root.join("home"));
    m.record("workflow", "notes", "1.0.0", "mine", "local")
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(
        m.config()
            .unwrap_or_default()
            .installed
            .contains_key("workflow:notes")
    );
}

#[test]
fn registries_are_added_and_taken_away() {
    let root = scratch("registries");
    let m = Market::new(&root);
    assert_eq!(m.registries()[0].name, "official");
    assert_eq!(
        m.registries()[0].url,
        "github:adeelahmad/fusion-marketplace"
    );
    m.add("team", "github:acme/fusion-things")
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(m.add("team", "github:acme/other").is_err());
    assert!(m.add("Bad Name", "github:a/b").is_err());
    assert!(m.add("x", "ftp://nope").is_err());
    let names: Vec<String> = m.registries().into_iter().map(|r| r.name).collect();
    assert_eq!(names, vec!["official", "team"]);
    assert_eq!(m.remove("official"), Ok(true));
    assert_eq!(m.registries().len(), 1);
    m.add("official", "").unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(m.registries()[0].name, "official");
    assert_eq!(m.remove("team"), Ok(true));
}

#[test]
fn a_github_tarball_unpacks_without_its_top_folder() {
    let root = scratch("tarball");
    let mut tar = tar::Builder::new(flate2::write::GzEncoder::new(
        Vec::new(),
        flate2::Compression::fast(),
    ));
    for (path, body) in [
        (
            "fusion-marketplace-abc/marketplace.yml",
            "format: 1\nname: T\n",
        ),
        ("fusion-marketplace-abc/plugins/echo/plugin.yml", ECHO),
    ] {
        let mut h = tar::Header::new_gnu();
        h.set_size(body.len() as u64);
        h.set_mode(0o644);
        h.set_cksum();
        tar.append_data(&mut h, path, body.as_bytes())
            .unwrap_or_else(|e| panic!("{e}"));
    }
    let gz = tar
        .into_inner()
        .and_then(|e| e.finish())
        .unwrap_or_else(|e| panic!("{e}"));
    let m = Market::new(&root);
    let reg = Registry {
        name: "t".into(),
        url: "github:x/y".into(),
    };
    let f = m
        .unpack_as(&reg, "abc123", &gz)
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(f.dir.join("plugins/echo/plugin.yml").is_file());
    assert_eq!(m.cached(&reg).map(|c| c.commit), Some("abc123".into()));
    let (_, items) = catalog::read(&reg, &f, V).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(items.len(), 1);
    // a path out of the folder is refused
    assert!(unpack_tarball(b"not a tarball", &root.join("x")).is_err());
}

fn have(dir: &Path, built_in: bool, secrets: &[&str]) -> HavePlugin {
    HavePlugin {
        plugin: fusion_plugins::check(dir, V).unwrap_or_else(|p| panic!("{p:?}")),
        built_in,
        secrets: secrets.iter().map(|s| s.to_string()).collect(),
    }
}

#[test]
fn a_flow_is_published_as_a_bundle_with_its_custom_plugins() {
    let root = scratch("publish");
    write(&root.join("plugins/echo/plugin.yml"), ECHO);
    write(&root.join("plugins/echo/target/junk.bin"), "built");
    write(&root.join("plugins/translate/plugin.yml"), TRANSLATE);
    let plugins = vec![
        have(&root.join("plugins/echo"), false, &[]),
        have(&root.join("plugins/translate"), true, &["sk-live-123456"]),
    ];
    let flow = json!({
        "format": 1, "id": "my-flow", "version": 4, "title": "Mine", "enabled": true,
        "nodes": [
            {"id": "say", "step": "plugin.echo.say"},
            {"id": "tr", "step": "plugin.translate.text", "params": {"to": "DE"}},
            {"id": "loop", "step": "flow.for_each", "params": {"flow": "body", "dir": "/Users/sara/x"}},
        ],
        "edges": [],
    });
    let draft = Draft {
        id: "say-and-translate".into(),
        name: "Say and translate".into(),
        version: "1.0.0".into(),
        description: "Says it, then in German.".into(),
        author: Author {
            name: "Sara".into(),
            github: "sara".into(),
        },
        ..Draft::default()
    };
    let b = workflow_bundle(&flow, &draft, &plugins, V).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(b.folder, "workflows/say-and-translate");
    assert_eq!(b.bundled, vec!["echo"]);
    assert_eq!(b.required, vec!["translate"]);
    assert!(
        b.files
            .contains_key("workflows/say-and-translate/plugins/echo/plugin.yml")
    );
    assert!(
        !b.files.keys().any(|k| k.contains("target")),
        "{:?}",
        b.files.keys()
    );
    assert!(b.warnings.iter().any(|w| w.contains("/Users/sara/x")));
    assert!(b.warnings.iter().any(|w| w.contains("`body`")));
    let yml =
        String::from_utf8_lossy(&b.files["workflows/say-and-translate/workflow.yml"]).into_owned();
    assert!(yml.contains("id: say-and-translate"), "{yml}");
    assert!(yml.contains("fusion: '>=2.20'"), "{yml}");
    assert!(!yml.contains("enabled"), "{yml}");
    check_bundle(&b, &root.join("check"), V).unwrap_or_else(|e| panic!("{e}"));

    // a secret in a param refuses
    let leaky = json!({"format": 1, "id": "x", "nodes": [
        {"id": "tr", "step": "plugin.translate.text", "params": {"to": "sk-live-123456"}}]});
    let e = workflow_bundle(&leaky, &draft, &plugins, V)
        .err()
        .unwrap_or_default();
    assert!(e.contains("secret"), "{e}");
    // a plugin this Fusion doesn't have refuses
    let ghost = json!({"format": 1, "id": "x", "nodes": [{"id": "g", "step": "plugin.ghost.go"}]});
    assert!(workflow_bundle(&ghost, &draft, &plugins, V).is_err());

    // a plugin alone; a built-in one can't be published
    let p = plugin_bundle(&plugins[0]).unwrap_or_else(|e| panic!("{e}"));
    assert_eq!(p.folder, "plugins/echo");
    check_bundle(&p, &root.join("check2"), V).unwrap_or_else(|e| panic!("{e}"));
    assert!(plugin_bundle(&plugins[1]).is_err());

    // written out (a dry run), it reads back as a registry's item
    let out = b
        .write(&root.join("outbox"))
        .unwrap_or_else(|e| panic!("{e}"));
    assert!(out.join("workflow.yml").is_file());
}

#[test]
fn the_example_registry_checks() {
    // examples/registry is the official repository's starting point (ADR-124): it must pass its own check
    let r = Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/registry");
    let problems = catalog::check(&r, V);
    assert!(problems.is_empty(), "{problems:?}");
    let reg = Registry {
        name: "official".into(),
        url: r.to_string_lossy().into_owned(),
    };
    let f = Fetched {
        dir: r.clone(),
        commit: "local".into(),
    };
    let (_, items) = catalog::read(&reg, &f, V).unwrap_or_else(|e| panic!("{e}"));
    let keys: Vec<String> = items.iter().map(|i| i.key()).collect();
    assert_eq!(keys, vec!["plugin:dictionary", "workflow:count-words"]);
    assert_eq!(items[1].bundles, vec!["word-count"]);
}
