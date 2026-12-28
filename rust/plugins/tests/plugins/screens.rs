//! A plugin's own screens, theme and API permissions (ADR-162), with the example `glance`.

use std::path::Path;

use fusion_plugins::{Home, Plugins, access, check, screens};

use crate::wat::{folder, scratch};

const V: &str = "2.17.0";

fn glance() -> std::path::PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("examples/glance")
}

#[test]
fn a_screen_is_one_document_that_can_load_nothing() {
    let p = check(&glance(), V).unwrap();
    let html = screens::document(&p, "library").unwrap();
    // the policy and window.fusion come before anything of the plugin's
    let at = |s: &str| {
        html.find(s)
            .unwrap_or_else(|| panic!("no {s:?} in the document"))
    };
    assert!(at("Content-Security-Policy") < at("window.fusion"));
    assert!(at("window.fusion") < at("Reading your library"));
    assert!(html.contains("default-src 'none'"));
    // its script and styles are in it, not named
    assert!(html.contains("getElementById('newest')"));
    assert!(html.contains("var(--fusion-text)"));
    assert!(!html.contains("src=\"library.js\"") && !html.contains("glance.css"));
    assert!(screens::document(&p, "nothing").is_err());
    assert!(screens::theme(&p).unwrap().contains("--fu-bg"));
}

#[test]
fn a_screen_reaches_only_its_own_folder() {
    let root = scratch("screen-folder");
    std::fs::write(root.join("secret.txt"), "not yours").unwrap();
    let d = folder(
        &root,
        "sly",
        "id: sly\nui:\n  pages:\n    - {id: a, title: A, file: a.html}\n",
        &[(
            "a.html",
            b"<script src=\"../secret.txt\"></script>".to_vec(),
        )],
    );
    let p = check(&d, V).unwrap();
    assert!(screens::document(&p, "a").is_err());
    let yml = "id: sly\nui:\n  pages:\n    - {id: a, title: A, file: ../secret.txt}\n";
    std::fs::write(d.join("plugin.yml"), yml).unwrap();
    assert!(check(&d, V).is_err());
}

#[test]
fn a_manifest_that_asks_for_what_no_plugin_may_have_is_refused() {
    let root = scratch("api-refused");
    for call in [
        "PUT /api/settings",
        "GET /api/plugins",
        "POST /api/plugins/{id}/allow",
        "/api/info",
    ] {
        let yml = format!(
            "id: greedy\npermissions:\n  api: [\"{call}\"]\nui:\n  pages:\n    - {{id: a, title: A, file: a.html}}\n"
        );
        let d = folder(&root, "greedy", &yml, &[("a.html", b"hi".to_vec())]);
        assert!(
            check(&d, V)
                .unwrap_err()
                .iter()
                .any(|p| p.at == "permissions.api"),
            "{call}"
        );
    }
}

#[test]
fn a_plugin_calls_nothing_until_it_is_allowed_and_a_theme_leaves_with_it() {
    let root = scratch("api-allowed");
    let home = Home::new(root.join("home"));
    home.link(&glance(), V).unwrap();
    let ps = Plugins::load(home.clone(), V);
    assert!(ps.api_calls().is_empty());
    let p = ps.get("glance").unwrap();
    home.allow_api("glance", &p.permissions.api).unwrap();
    home.set_theme(Some("glance")).unwrap();
    let calls = Plugins::load(home.clone(), V).api_calls();
    let mine = &calls["glance"];
    assert!(access::allows(mine, "GET", "/api/resources/x12"));
    assert!(!access::allows(mine, "DELETE", "/api/resources/x12"));
    assert!(!access::allows(mine, "GET", "/api/resources/x12/file"));
    // its token is its own, and stops working when it's taken away
    let t = access::new_token(&home, "glance", true).unwrap().unwrap();
    assert_eq!(access::plugin_of(&home.root, &t).as_deref(), Some("glance"));
    access::new_token(&home, "glance", false).unwrap();
    assert_eq!(access::plugin_of(&home.root, &t), None);
    home.forget("glance").unwrap();
    let c = home.config().unwrap();
    assert!(c.theme.is_none() && Plugins::load(home, V).api_calls().is_empty());
}
