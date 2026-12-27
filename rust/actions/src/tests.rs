use serde_json::json;

use crate::*;

#[test]
fn every_action_has_a_good_name_and_is_a_real_route() {
    let mut seen = std::collections::HashSet::new();
    for a in registry::ACTIONS {
        assert!(
            a.name
                .chars()
                .all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '_'),
            "{}",
            a.name
        );
        assert!(seen.insert(a.name), "{} twice", a.name);
        assert!(
            !a.summary.is_empty() && a.summary.ends_with('.'),
            "{}",
            a.name
        );
        assert!(
            never(a.method, a.path).is_none(),
            "{} is out of reach",
            a.name
        );
        assert!(
            route_of(a.method, &a.path.replace('{', "x").replace('}', "")).is_some()
                || routes()
                    .iter()
                    .any(|r| r.method == a.method && shape(&r.path) == shape(a.path)),
            "{} {} {} isn't a route Fusion has (rust/actions/routes.json)",
            a.name,
            a.method,
            a.path
        );
        if let Some(u) = a.undo {
            assert!(
                action(u.action).is_some(),
                "{}'s undo {} isn't an action",
                a.name,
                u.action
            );
        }
        let spec = a.spec();
        assert_eq!(spec["function"]["name"], a.name);
    }
    assert!(registry::ACTIONS.len() >= 80, "{}", registry::ACTIONS.len());
}

#[test]
fn the_routes_list_is_read() {
    assert!(routes().len() > 500, "{}", routes().len());
    assert!(route_of("GET", "/api/collections/12").is_some());
    assert!(route_of("DELETE", "/api/collections/12").is_some());
    assert!(route_of("GET", "/api/nothing/here/at/all").is_none());
}

#[test]
fn a_spec_has_the_path_params_and_the_required_ones() {
    let a = action("collection_add").unwrap();
    let s = a.spec();
    let p = &s["function"]["parameters"];
    assert_eq!(p["properties"]["ids"]["type"], "array");
    assert_eq!(p["properties"]["cid"]["type"], "string");
    let req: Vec<&str> = p["required"]
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|v| v.as_str())
        .collect();
    assert_eq!(req, ["cid", "ids"]);
    assert!(
        s["function"]["description"]
            .as_str()
            .unwrap()
            .contains("Changes something")
    );
}

#[test]
fn a_call_fills_the_path_and_puts_the_rest_in_the_body_or_query() {
    let a = action("collection_add").unwrap();
    let c = a
        .request(&json!({"cid": 7, "ids": [1, 2], "action": "add"}))
        .unwrap();
    assert_eq!(c.method, "POST");
    assert_eq!(c.path, "/api/collections/7/items");
    assert_eq!(c.body, Some(json!({"ids": [1, 2], "action": "add"})));
    let s = action("search")
        .unwrap()
        .request(&json!({"q": "budget lahore", "per_page": 5}))
        .unwrap();
    assert_eq!(s.path, "/api/search");
    assert!(s.query.contains(&("q".into(), "budget lahore".into())));
    assert!(s.query.contains(&("per_page".into(), "5".into())));
    assert_eq!(s.body, None);
    assert!(s.uri().starts_with("/api/search?"), "{}", s.uri());
    assert!(s.uri().contains("q=budget%20lahore"), "{}", s.uri());
    // a name with / in it stays one part of the address
    let p = action("person")
        .unwrap()
        .request(&json!({"name": "Ali/Khan ?"}))
        .unwrap();
    assert_eq!(p.path, "/api/people/Ali%2FKhan%20%3F");
    assert!(
        action("person")
            .unwrap()
            .request(&json!({}))
            .unwrap_err()
            .contains("name is needed")
    );
    assert!(
        action("person")
            .unwrap()
            .request(&json!({"name": ".."}))
            .is_err()
    );
}

#[test]
fn what_no_agent_may_call() {
    for (m, p) in [
        ("PUT", "/api/assistant/settings"),
        ("POST", "/api/assistant/permissions/3"),
        ("POST", "/api/approvals/4/answer"),
        ("POST", "/api/spend/grants/2"),
        ("PUT", "/api/spend/budgets"),
        ("POST", "/api/plugins/x/allow"),
        ("POST", "/api/python/approve"),
        ("POST", "/api/settings/secret"),
        ("GET", "/api/mcp/token"),
        ("PUT", "/api/tune/hub"),
        ("POST", "/api/login"),
        ("PUT", "/api/usage-stats"),
        ("PUT", "/api/ask/settings"),
        ("GET", "/api/remote-app"),
        ("PUT", "/api/remote-app"),
        ("POST", "/api/remote-app/signout"),
        ("GET", "/api/phones"),
        ("POST", "/api/phones/pair"),
        ("PATCH", "/api/phones/p1"),
        ("GET", "/etc/passwd"),
        ("GET", "/api/files/../../x"),
    ] {
        let hub = p == "/api/tune/hub";
        assert_eq!(never(m, p).is_some(), !hub, "{m} {p}");
    }
    assert!(never("GET", "/api/approvals").is_none());
    assert!(never("GET", "/api/spend/budgets").is_none());
    assert!(never("GET", "/api/collections").is_none());
}

#[test]
fn risks_from_the_method_and_the_path() {
    assert_eq!(risk_of("GET", "/api/collections"), Risk::Read);
    assert_eq!(risk_of("POST", "/api/collections"), Risk::Change);
    assert_eq!(risk_of("DELETE", "/api/collections/3"), Risk::Destructive);
    assert_eq!(
        risk_of("POST", "/api/tune/adapters/x/publish"),
        Risk::Destructive
    );
    assert_eq!(risk_of("POST", "/api/tune/chat/train"), Risk::Paid);
    assert_eq!(risk_of("POST", "/api/sandboxes/pools/a/start"), Risk::Paid);
    assert_eq!(risk_of("GET", "/api/storage/browse"), Risk::Local);
    assert_eq!(risk_of("GET", "/api/tune/train"), Risk::Read);
    // a named action's own risk wins (training a search adapter runs here, for nothing)
    assert_eq!(route_risk("POST", "/api/tune/train"), Risk::Change);
    assert_eq!(
        route_risk("DELETE", "/api/collections/9"),
        Risk::Destructive
    );
    assert_eq!(builtin_risk("bash"), Risk::Local);
    assert_eq!(builtin_risk("graph_forget"), Risk::Destructive);
    assert_eq!(builtin_risk("search_words"), Risk::Read);
}

#[test]
fn what_each_mode_lets_run() {
    use Need::{Ask, Run};
    use Risk::*;
    let table = [
        // risk, allowed, ask, autopilot, everything
        (Read, false, Ask, Run, Run),
        (Change, false, Ask, Run, Run),
        (Local, false, Ask, Ask, Run),
        (Local, true, Run, Run, Run),
        (Destructive, false, Ask, Ask, Run),
        (Destructive, true, Run, Run, Run),
        (Paid, false, Ask, Ask, Run),
        (Paid, true, Ask, Ask, Run),
        (Read, true, Run, Run, Run),
    ];
    for (risk, allowed, ask, auto, all) in table {
        assert_eq!(
            decide(Mode::Ask, risk, allowed),
            ask,
            "ask {risk:?} {allowed}"
        );
        assert_eq!(
            decide(Mode::Autopilot, risk, allowed),
            auto,
            "auto {risk:?} {allowed}"
        );
        assert_eq!(
            decide(Mode::Everything, risk, allowed),
            all,
            "all {risk:?} {allowed}"
        );
    }
    assert_eq!(Mode::default(), Mode::Autopilot);
    assert_eq!(Mode::from_word("dangerous"), Some(Mode::Everything));
    assert_eq!(serde_json::to_value(Mode::Ask).unwrap(), "ask");
}

#[test]
fn a_grant_for_local_covers_every_local_tool() {
    assert_eq!(grant_key("bash", Risk::Local, None), "local");
    assert_eq!(grant_key("read_file", Risk::Local, None), "local");
    assert_eq!(
        grant_key("collection_delete", Risk::Destructive, None),
        "collection_delete"
    );
    assert_eq!(
        grant_key(
            "fusion_api",
            Risk::Destructive,
            Some(("delete", "/api/collections/4"))
        ),
        "fusion_api DELETE /api/collections/4"
    );
    assert_eq!(
        grant_key(
            "fusion_api",
            Risk::Destructive,
            Some(("DELETE", "/api/collections/{id}"))
        ),
        "fusion_api DELETE /api/collections/{}"
    );
}

#[test]
fn finding_routes_by_words() {
    let found = find_routes("datasets versions", "", 50);
    assert!(!found.is_empty());
    assert!(
        found
            .iter()
            .all(|r| r.path.contains("datasets") && r.path.contains("versions"))
    );
    // what no agent may call isn't offered
    assert!(find_routes("approvals answer", "POST", 50).is_empty());
    let line = route_line(route_of("POST", "/api/collections").unwrap());
    assert!(line.starts_with("POST /api/collections [change]"), "{line}");
    assert!(line.contains("tool collection_create"), "{line}");
}

#[test]
fn an_undo_gets_the_answer_and_the_renames() {
    let a = action("tag_add").unwrap();
    let u = a.undo.unwrap();
    let args = undo_args(
        &u,
        &json!({"target": "r3", "add": ["x"]}),
        &json!({"ok": true, "tags": ["x"]}),
    );
    assert_eq!(args["remove"], json!(["x"]));
    assert_eq!(args["target"], "r3");
    let c = action("collection_create").unwrap();
    let args = undo_args(&c.undo.unwrap(), &json!({"name": "n"}), &json!({"id": 9}));
    assert_eq!(args["id"], 9);
}
