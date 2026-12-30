use serde_json::json;

use crate::*;

#[test]
fn every_action_has_a_good_name_and_is_a_real_route() {
    let mut seen = std::collections::HashSet::new();
    for a in all() {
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
    assert!(all().count() >= 300, "{}", all().count());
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

/// `level!:a|b` instead of `level:a|b!` once gave the AI a value called "level!", which no route reads.
#[test]
fn every_value_has_a_plain_name_and_is_asked_for_once() {
    for a in all() {
        let spec = a.spec();
        let p = &spec["function"]["parameters"];
        for name in p["properties"].as_object().unwrap().keys() {
            assert!(
                name.chars()
                    .all(|c| c.is_ascii_alphanumeric() || "_-.".contains(c)),
                "{}: {name:?} isn't a plain name (the ! goes last: level:a|b!)",
                a.name
            );
        }
        let mut needed: Vec<_> = p["required"].as_array().unwrap().iter().collect();
        let all = needed.len();
        needed.sort_by_key(|v| v.to_string());
        needed.dedup();
        assert_eq!(needed.len(), all, "{}: something is needed twice", a.name);
    }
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
        ("GET", "/api/plugins/x/as/api/files"),
        ("POST", "/api/plugins/x/token"),
        ("POST", "/api/python/approve"),
        ("POST", "/api/settings/secret"),
        ("GET", "/api/mcp/token"),
        ("PUT", "/api/tune/hub"),
        ("POST", "/api/login"),
        ("PUT", "/api/usage-stats"),
        ("POST", "/api/feature-use/works"),
        ("PUT", "/api/ask/settings"),
        ("GET", "/api/remote-app"),
        ("PUT", "/api/remote-app"),
        ("POST", "/api/remote-app/signout"),
        ("POST", "/api/backups/passphrase"),
        ("POST", "/api/backups/places"),
        ("POST", "/api/storage/asks/1"),
        ("POST", "/api/backups/recovery"),
        ("POST", "/api/function-keys"),
        ("GET", "/api/mesh/phone"),
        ("POST", "/api/triage/delete/confirm"),
        ("POST", "/api/app-keys"),
        ("POST", "/api/browsers"),
        ("GET", "/api/phones"),
        ("GET", "/api/logins"),
        ("POST", "/api/logins/point"),
        ("GET", "/api/logins/point/../state"),
        ("GET", "/api/logins/state"),
        ("POST", "/api/logins/asks/3"),
        ("POST", "/api/logins/managers/keepass-1/unlock"),
        ("POST", "/api/phones/pair"),
        ("PATCH", "/api/phones/p1"),
        ("POST", "/api/encryption/databases"),
        ("POST", "/api/backups/recovery"),
        ("POST", "/api/backups/passphrase"),
        ("POST", "/api/backups/gpg"),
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
fn an_export_of_everything_is_asked_about_every_time() {
    let a = action("export_everything").unwrap();
    assert!(every_time(&grant_key(a.name, a.risk, None)));
    assert!(every_time(&grant_key(
        "fusion_api",
        a.risk,
        Some((a.method, a.path))
    )));
    assert!(!every_time(&grant_key(
        "export_everything_stop",
        Risk::Change,
        None
    )));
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
    assert!(args.get("add").is_none(), "{args}");
    assert_eq!(args["target"], "r3");
    let c = action("collection_create").unwrap();
    let args = undo_args(&c.undo.unwrap(), &json!({"name": "n"}), &json!({"id": 9}));
    assert_eq!(args["id"], 9);
}

/// The gate (ADR-154): a feature's routes can be asked for in words, or left-out.txt says why not.
#[test]
fn every_route_can_be_asked_for_or_says_why_not() {
    let key = |m: &str, p: &str| format!("{m} {}", shape(p));
    let mut left = std::collections::HashSet::new();
    let mut why = "";
    for line in include_str!("../left-out.txt").lines().map(str::trim) {
        if line.is_empty() || line.starts_with('#') {
            continue;
        }
        if let Some(reason) = line.strip_prefix('[').and_then(|l| l.strip_suffix(']')) {
            why = reason;
            continue;
        }
        assert!(
            why.len() > 20,
            "{line} in left-out.txt has no reason above it"
        );
        let (m, p) = line.split_once(' ').unwrap_or((line, ""));
        assert!(left.insert(key(m, p)), "{line} is in left-out.txt twice");
    }
    let named: std::collections::HashSet<String> = all().map(|a| key(a.method, a.path)).collect();
    let missing: Vec<String> = routes()
        .iter()
        .filter(|r| never(&r.method, &r.path).is_none())
        .filter(|r| {
            let k = key(&r.method, &r.path);
            !named.contains(&k) && !left.contains(&k)
        })
        .map(|r| format!("{} {}", r.method, r.path))
        .collect();
    assert!(
        missing.is_empty(),
        "these can't be asked for by talking to Fusion. Give each a line in rust/actions/src/more.rs (what it does, and \
         what people say when they want it), or list it in rust/actions/left-out.txt under a reason:\n{}",
        missing.join("\n")
    );
    let have: std::collections::HashSet<String> =
        routes().iter().map(|r| key(&r.method, &r.path)).collect();
    let stale: Vec<&String> = left
        .iter()
        .filter(|k| named.contains(*k) || !have.contains(*k))
        .collect();
    assert!(stale.is_empty(), "take these off left-out.txt: {stale:?}");
}

#[test]
fn a_copy_is_made_of_the_recording_named() {
    let c = action("copy_blurred")
        .and_then(|a| a.request(&json!({"target": "m5"})).ok())
        .unwrap();
    assert_eq!(c.path, "/api/flows/video-blur/runs");
    assert_eq!(c.body, Some(json!({"scope": {"by": "ids", "ids": ["m5"]}})));
}

#[test]
fn what_to_make_goes_into_the_workflow_and_what_is_not_said_is_left_out() {
    let c = action("make_text")
        .and_then(|a| {
            a.request(&json!({"about": "a note to Mum", "files": ["m3"]}))
                .ok()
        })
        .unwrap();
    assert_eq!(c.path, "/api/flows/make-text/runs");
    assert_eq!(
        c.body,
        Some(
            json!({"scope": {"by": "none"}, "input": {"about": "a note to Mum", "files": ["m3"]}})
        )
    );
}

#[test]
fn fixed_arguments_names_and_ways_to_say_it_hold_together() {
    for a in all() {
        assert!(
            a.with.is_empty()
                || serde_json::from_str::<serde_json::Map<String, serde_json::Value>>(a.with)
                    .is_ok(),
            "{}",
            a.name
        );
        for (arg, list, _) in a.names() {
            assert!(
                action(list).is_some_and(|l| l.method == "GET"),
                "{}: {list}",
                a.name
            );
            assert!(
                a.path_params().contains(&arg) || parse_params(a.params).iter().any(|p| p.0 == arg),
                "{}: {arg}",
                a.name
            );
        }
        // its own phrases find it among the first few
        for p in a.say.split('|').map(str::trim).filter(|p| !p.is_empty()) {
            assert!(
                closest(p, 8).iter().any(|f| f.action.name == a.name),
                "{:?} doesn't find {}",
                p,
                a.name
            );
        }
    }
    assert!(pages().len() > 80 && pages().iter().all(|p| p.href.starts_with('/')));
}

#[test]
fn a_secret_in_a_body_and_a_far_reaching_setting() {
    assert!(holds_secret(&json!({"token": "abc"})));
    assert!(holds_secret(&json!({"params": {"secret_access_key": "x"}})));
    assert!(holds_secret(&json!([{"user_password": "x"}])));
    assert!(!holds_secret(
        &json!({"max_tokens": 5, "ai_context_tokens": "9", "token": ""})
    ));
    assert!(!holds_secret(&json!({"path": "secret garden.pdf"})));
    let settings = |b: Value| call_risk("POST", "/api/settings", &b);
    assert_eq!(settings(json!({"workers": 2})), Risk::Change);
    assert_eq!(
        settings(json!({"workers": 2, "ai_base_url": "https://x.example"})),
        Risk::Destructive
    );
    assert_eq!(settings(json!({"whisper_bin": "/x"})), Risk::Destructive);
    let event = |b: Value| call_risk("PUT", "/api/calendar/events/1f", &b);
    assert_eq!(event(json!({"title": "Dinner"})), Risk::Change);
    assert_eq!(
        event(json!({"title": "Dinner", "tell": true})),
        Risk::Destructive
    );
    assert_eq!(
        event(json!({"title": "Dinner", "tell": false})),
        Risk::Change
    );
    let new = |b: Value| call_risk("POST", "/api/calendar/events", &b);
    assert_eq!(new(json!({"words": "Dentist Monday 9am"})), Risk::Change);
    assert_eq!(
        new(json!({"title": "Dinner", "guests": ["ann@example.com"]})),
        Risk::Destructive
    );
    let undo = |b: Value| call_risk("POST", "/api/calendar/undo", &b);
    assert_eq!(undo(json!({"undo": "1f"})), Risk::Change);
    assert_eq!(undo(json!({"undo": "1f", "tell": true})), Risk::Destructive);
}

#[test]
#[ignore = "prints what no AI may call"]
fn print_never() {
    for r in routes()
        .iter()
        .filter(|r| never(&r.method, &r.path).is_some())
    {
        println!("NEVER {} {}", r.method, r.path);
    }
}

#[test]
fn asking_and_telling() {
    for q in [
        "what labels have I used",
        "do I have a backup",
        "is the computer struggling",
        "which folders are watched",
    ] {
        assert!(asks(q), "{q}");
    }
    for q in [
        "do the transcription of recording 6 again",
        "can you pause",
        "back up now",
        "haz una copia",
    ] {
        assert!(!asks(q), "{q}");
    }
}

/// How often the right action is among the ones a model is shown, for requests written apart from the registry.
#[test]
fn plain_requests_find_their_action() {
    let (mut all_n, mut first, mut few) = (0u32, 0u32, 0u32);
    let mut missed = Vec::new();
    for line in include_str!("../asks.txt")
        .lines()
        .filter(|l| !l.starts_with('#') && !l.is_empty())
    {
        let (want, said) = line.split_once(" | ").unwrap_or((line, ""));
        for w in want.split(' ') {
            assert!(action(w).is_some(), "{w} isn't an action");
        }
        let got = closest(said, 10);
        let at = got
            .iter()
            .position(|f| want.split(' ').any(|w| w == f.action.name));
        all_n += 1;
        first += u32::from(at == Some(0));
        few += u32::from(at.is_some());
        if at.is_none() {
            missed.push(format!(
                "{want}: {said} -> {:?}",
                got.iter()
                    .take(4)
                    .map(|f| f.action.name)
                    .collect::<Vec<_>>()
            ));
        }
    }
    println!(
        "{all_n} requests: first {first}, in ten {few}\n{}",
        missed.join("\n")
    );
    assert!(few * 100 >= all_n * 95, "in ten: {few} of {all_n}");
}

/// `ASKS=file cargo test --release print_choices -- --ignored --nocapture`: each request's nearest actions as JSON.
#[test]
#[ignore = "prints what a model picks from, for trying other ways to ask it"]
fn print_choices() {
    let path = std::env::var("ASKS").unwrap_or_else(|_| "asks.txt".into());
    for line in std::fs::read_to_string(path).unwrap().lines() {
        let Some((want, said)) = line.split_once(" | ").filter(|_| !line.starts_with('#')) else {
            continue;
        };
        let near: Vec<Value> = closest(said, 12)
            .iter()
            .map(|f| json!([f.action.name, f.action.short(), f.score, f.said]))
            .collect();
        println!(
            "{}",
            json!({"want": want.split(' ').collect::<Vec<_>>(), "said": said, "near": near})
        );
    }
}

/// Every action as `[name, short, summary, ways to say it]`, for the same trials.
#[test]
#[ignore = "prints the actions, for trying other ways to find them"]
fn print_actions() {
    for a in all() {
        println!("{}", json!([a.name, a.short(), a.summary, a.say]));
    }
}

#[test]
fn a_request_by_its_meaning() {
    // nearest to one text at a time: that text's action, or a question
    let texts = texts();
    let near = |want: &str| -> Vec<f32> {
        texts
            .iter()
            .map(|(a, t)| {
                if t == want || a.is_some_and(|a| a.name == want) {
                    0.9
                } else {
                    0.4
                }
            })
            .collect()
    };
    let m = meant("let us have some quiet", &near("pause"), 5, false);
    assert!(
        !m.question && m.clear && m.near[0].action.name == "pause",
        "{:?}",
        m.near[0].action.name
    );
    assert!(meant("what did they say", &near("what was decided"), 5, false).question);
    assert_eq!(
        page_asked("open the backups page").map(|p| p.label.as_str()),
        Some("Backups")
    );
    assert_eq!(
        page_asked("Take me to the map").map(|p| p.href.as_str()),
        Some("/graph")
    );
    assert_eq!(
        page_asked("open the graph").map(|p| p.href.as_str()),
        Some("/graph")
    );
    assert_eq!(
        page_asked("open the workflows page").map(|p| p.href.as_str()),
        Some("/workflows")
    );
    assert_eq!(
        page_asked("go to the people page").map(|p| p.href.as_str()),
        Some("/people")
    );
    assert!(page_asked("open the garage door").is_none());
    assert!(page_asked("pause everything").is_none());
}

#[test]
fn an_edit_goes_back_to_what_was_there() {
    use crate::back::{calls, look, named};
    let args = json!({"id": 7, "name": "New"});
    let l = look("collection_rename", &args).unwrap();
    assert_eq!(
        (l.method.as_str(), l.path.as_str()),
        ("GET", "/api/collections/7")
    );
    let back = calls(
        "collection_rename",
        &args,
        &json!({"id": 7, "name": "Old", "description": "d"}),
        &json!({}),
    );
    assert_eq!(back[0].path, "/api/collections/7");
    assert_eq!(back[0].body, Some(json!({"name": "Old"})));
    // without the old value, nothing is promised
    assert!(calls("collection_rename", &args, &json!(null), &json!({})).is_empty());
    // each merge comes apart, the last one first
    let m = calls(
        "people_merge",
        &json!({"into": "A", "names": ["B", "C"]}),
        &json!(null),
        &json!({"merges": [{"id": 1}, {"id": 2}]}),
    );
    let paths: Vec<&str> = m.iter().map(|c| c.path.as_str()).collect();
    assert_eq!(paths, ["/api/merges/2/undo", "/api/merges/1/undo"]);
    // only what this step added comes out again
    let add = json!({"cid": 3, "ids": [1, 2]});
    let count = |a: i64, b: i64| {
        calls(
            "collection_add",
            &add,
            &json!({"count": a}),
            &json!({"added": 2, "collection": {"count": b}}),
        )
    };
    assert_eq!(
        count(4, 6)[0].body,
        Some(json!({"ids": [1, 2], "action": "remove"}))
    );
    assert!(count(4, 5).is_empty());
    let t = calls(
        "tag_add",
        &json!({"target": "r3", "add": ["a", "b"]}),
        &json!(null),
        &json!({"added": ["b"]}),
    );
    assert_eq!(t[0].body, Some(json!({"remove": ["b"]})));
    // a raw call is known by its action
    let (tool, args) = named("PATCH", "/api/dictionary/x1", &json!({"text": "t"})).unwrap();
    assert_eq!((tool, &args["id"]), ("dictionary_edit", &json!("x1")));
    let old = json!({"items": [{"id": "x1", "text": "was"}]});
    assert_eq!(
        calls(tool, &args, &old, &json!({}))[0].body,
        Some(json!({"text": "was"}))
    );
}
