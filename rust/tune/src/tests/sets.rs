//! Similarity sets (ADR-117) in a copy of the fixture's catalogue: a set built from a line and a whole recording,
//! "not similar" bringing the next nearest, "similar" closing the passage, taken back opening it again, the audit
//! trail, and the answers in the `similar-passages` dataset with both passages and where they came from.

use serde_json::Value;

use super::{call, fixture};

fn ids(v: &Value) -> Vec<i64> {
    v["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["id"].as_i64().unwrap())
        .collect()
}

#[test]
fn a_set_asks_nearest_first_and_closes_on_similar() {
    let h = fixture("sets").unwrap();
    super::flow::index(&h);
    let api = &h.api;

    // nothing chosen: said plainly
    let (s, v) = call(api, "POST /api/tune/sets", &[], &[], "{}");
    assert_eq!(s, 400, "{v}");

    let (s, v) = call(
        api,
        "POST /api/tune/sets",
        &[],
        &[],
        r#"{"lines": [{"media_id": 1, "idx": 3}], "resources": ["m2"], "passages": [{"text": "a payment to the bank"}]}"#,
    );
    assert_eq!(s, 200, "{v}");
    let set = v["set"]["id"].as_i64().unwrap();
    let seeds = v["set"]["passages"].as_i64().unwrap();
    assert!(seeds >= 3, "{v}");
    assert!(v["set"]["made"]["pairs"].as_i64().unwrap() >= 2, "{v}");

    let route = "GET /api/tune/sets/{id}/pairs";
    let sid = set.to_string();
    let (s, v) = call(api, route, &[("id", &sid)], &[], "");
    assert_eq!(s, 200, "{v}");
    let first = v["pairs"][0].clone();
    // one pair per chosen passage, the chosen passage on the left, its nearest first
    assert_eq!(first["rank"], 1, "{first}");
    assert_eq!(first["why"], "seed");
    let seed = first["seed"].as_str().unwrap().to_string();
    assert_eq!(first["a"]["ref"], seed.as_str());
    let shown: Vec<&str> = v["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|p| p["seed"].as_str().unwrap())
        .collect();
    let mut once = shown.clone();
    once.dedup();
    assert_eq!(shown, once, "one pair per passage at a time");

    // not similar: the next nearest comes for that passage, never the same pair again
    let p1 = first["id"].as_i64().unwrap();
    let (s, _) = call(
        api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &p1.to_string())],
        &[],
        r#"{"label": "not_similar"}"#,
    );
    assert_eq!(s, 200);
    let (_, v) = call(api, route, &[("id", &sid)], &[], "");
    let next = v["pairs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|p| p["seed"] == seed.as_str())
        .cloned()
        .unwrap();
    assert_ne!(next["id"].as_i64().unwrap(), p1);
    assert_eq!(next["rank"], 2);

    // similar: the passage is closed, its candidates not shown are gone
    let p2 = next["id"].as_i64().unwrap();
    call(
        api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &p2.to_string())],
        &[],
        r#"{"label": "similar"}"#,
    );
    let (_, v) = call(api, route, &[("id", &sid)], &[], "");
    assert!(
        v["pairs"]
            .as_array()
            .unwrap()
            .iter()
            .all(|p| p["seed"] != seed.as_str()),
        "{v}"
    );
    assert_eq!(v["set"]["closed"], 1, "{v}");
    assert_eq!(v["set"]["similar"], 1);
    assert_eq!(v["set"]["not_similar"], 1);

    // taken back: open again, with that pair waiting
    call(
        api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &p2.to_string())],
        &[],
        r#"{"label": "undo"}"#,
    );
    let (_, v) = call(api, route, &[("id", &sid)], &[], "");
    assert_eq!(v["set"]["closed"], 0, "{v}");
    assert!(ids(&v).contains(&p2), "{v}");
    call(
        api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &p2.to_string())],
        &[],
        r#"{"label": "similar"}"#,
    );

    // the audit trail: every answer in order, the one taken back too
    let (s, v) = call(
        api,
        "GET /api/tune/pairs/{id}/history",
        &[("id", &p2.to_string())],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    let said: Vec<&str> = v["history"]
        .as_array()
        .unwrap()
        .iter()
        .map(|x| x["answer"].as_str().unwrap())
        .collect();
    assert_eq!(said, ["similar", "taken back", "similar"]);

    // the dataset: both passages, the answer as 1/0, where they came from
    let (s, v) = call(api, "POST /api/tune/dataset", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["dataset"]["dataset"], "similar-passages");
    assert_eq!(v["dataset"]["added"], 2, "{v}");
    let st = api.store().unwrap();
    let d = fusion_datasets::store::find(&st, "similar-passages")
        .unwrap()
        .unwrap();
    let ver = fusion_datasets::store::version(&st, d.id, 1)
        .unwrap()
        .unwrap();
    let rows = fusion_datasets::store::members(
        &st,
        ver.id,
        Some(fusion_datasets::store::KEPT),
        None,
        0,
        100,
    )
    .unwrap();
    assert_eq!(rows.len(), 2);
    let labels: Vec<i64> = rows
        .iter()
        .map(|r| r["data"]["label"].as_i64().unwrap())
        .collect();
    assert!(labels.contains(&1) && labels.contains(&0), "{rows:?}");
    assert!(rows.iter().all(|r| {
        r["data"]["sentence2"]
            .as_str()
            .is_some_and(|x| !x.is_empty())
    }));
    assert!(rows.iter().all(|r| r["data"]["sets"][0] == set));

    // an answer changed: its old row leaves the draft
    call(
        api,
        "POST /api/tune/pairs/{id}/label",
        &[("id", &p1.to_string())],
        &[],
        r#"{"label": "similar"}"#,
    );
    let (_, v) = call(api, "POST /api/tune/dataset", &[], &[], "");
    assert_eq!(v["dataset"]["dropped"], 1, "{v}");

    // the list
    let (_, v) = call(api, "GET /api/tune/sets", &[], &[], "");
    assert_eq!(v["sets"][0]["id"], set);
}
