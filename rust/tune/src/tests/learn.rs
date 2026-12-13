//! The learning loop end to end in a copy of the fixture's catalogue (ADR-103, plan unit LL), through the API as the
//! Learning page and agents use it, with invented face prints (a small adapter trained on the CPU here):
//! corrections -> a frozen dataset version -> an adapter -> judged against the model in use on held-out answers ->
//! the owner's OK -> used; corrections that teach it wrong -> kept out; roll back; switch by itself; the loop by
//! itself; the budget stopping it.

use serde_json::{Value, json};

use super::{call, fixture, tables};
use crate::learn::demo;
use crate::same::{self, Kind};

fn loop_of(v: &Value, kind: &str) -> Value {
    v["loops"]
        .as_array()
        .unwrap()
        .iter()
        .find(|l| l["kind"] == kind)
        .cloned()
        .unwrap()
}

fn run(api: &std::sync::Arc<fusion_reads::api::Api>, body: &str) -> Value {
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/run",
        &[("kind", "face")],
        &[],
        body,
    );
    assert_eq!(s, 200, "{v}");
    v
}

#[test]
fn corrections_train_judge_switch_roll_back_and_stop() {
    let h = fixture("learn-loop").unwrap();
    let api = &h.api;
    let home = h.home();

    // a GET makes no table
    let before = tables(api).unwrap();
    let (s, v) = call(api, "GET /api/learning", &[], &[], "");
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["loops"].as_array().unwrap().len(), 3);
    let face = loop_of(&v, "face");
    assert_eq!(face["corrections"], 0);
    assert!(face["in_use"].is_null());
    assert_eq!(face["settings"]["switch"], "ask");
    assert_eq!(face["settings"]["auto"], false);
    assert_eq!(
        tables(api).unwrap(),
        before,
        "GET /api/learning made a table"
    );

    // no corrections: the run says what to do
    let r = run(api, "");
    assert_eq!(r["state"], "needs_corrections", "{r}");
    assert!(
        r["note"].as_str().unwrap().contains("/same?kind=face"),
        "{r}"
    );

    // corrections: invented faces of four people, pairs picked as the page picks them, answered as the truth says
    let st = api.store().unwrap();
    let truth = demo::invent_faces(&st, 6, 8, 7).unwrap();
    assert_eq!(truth.len(), 48);
    let picked = demo::pick(&st, Kind::Face, 250, 11).unwrap();
    assert!(picked.len() >= 200, "{}", picked.len());
    let judge = |a: &str, b: &str| demo::same_person(&truth, a, b);
    assert_eq!(
        demo::answer_waiting(&st, Kind::Face, 100, &judge).unwrap(),
        100
    );

    // turn 1: frozen in version 1 of same-faces, trained, better than the model as it is, waits for the owner
    let r1 = run(api, "");
    assert_eq!(r1["state"], "waiting", "{r1}");
    assert_eq!(r1["corrections"], 100);
    assert_eq!(r1["new"], 100);
    assert_eq!(r1["dataset"], "same-faces");
    assert_eq!(r1["version"], 1);
    assert_eq!(r1["current"], "");
    let (b1, c1) = (
        r1["base_score"].as_f64().unwrap(),
        r1["candidate_score"].as_f64().unwrap(),
    );
    assert!(c1 > b1 + 0.01, "{r1}");
    assert_eq!(r1["current_score"].as_f64().unwrap(), b1);
    assert_eq!(r1["can"], json!(["switch", "keep"]));
    let cand1 = r1["candidate"].as_str().unwrap().to_string();
    let id1 = r1["id"].as_i64().unwrap().to_string();
    {
        use fusion_datasets::store as ds;
        let d = ds::find(&st, "same-faces").unwrap().unwrap();
        let v1 = ds::version(&st, d.id, 1).unwrap().unwrap();
        assert!(v1.frozen(), "the version it learnt from is frozen");
    }
    // nothing switched yet
    assert_eq!(crate::learn::in_use(&home, Kind::Face), None);

    // again with nothing new: says so, trains nothing
    let r = run(api, "");
    assert_eq!(r["state"], "no_new", "{r}");
    assert!(r["candidate"].is_null());

    // the owner keeps what is in use, then changes their mind: switched
    let (s, v) = call(
        api,
        "POST /api/learning/runs/{id}/keep",
        &[("id", &id1)],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "kept");
    assert_eq!(v["can"], json!(["switch"]));
    let (s, v) = call(
        api,
        "POST /api/learning/runs/{id}/keep",
        &[("id", &id1)],
        &[],
        "",
    );
    assert_eq!(s, 400, "a kept run can't be kept again: {v}");
    let (s, v) = call(
        api,
        "POST /api/learning/runs/{id}/switch",
        &[("id", &id1)],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "switched");
    assert_eq!(
        crate::learn::in_use(&home, Kind::Face).as_deref(),
        Some(cand1.as_str())
    );
    let (_, v) = call(api, "GET /api/learning", &[], &[], "");
    let face = loop_of(&v, "face");
    assert_eq!(face["in_use"], cand1);
    assert_eq!(face["can_roll_back"], true);
    assert_eq!(face["in_use_score"].as_f64().unwrap(), c1);

    // corrections that teach it wrong (the training answers changed to the opposite, the held-out ones left true):
    // the new adapter is worse than the one in use on held-out answers, and is kept out
    let flipped = same::answered(&st, Kind::Face)
        .unwrap()
        .into_iter()
        .filter(|a| crate::store::split_of(&a.a_ref) == "train")
        .collect::<Vec<_>>();
    assert!(flipped.len() > 20);
    for a in &flipped {
        let wrong = if a.same {
            same::Answer::NotSame
        } else {
            same::Answer::Same
        };
        same::answer(&st, a.id, Some(wrong), "test").unwrap();
    }
    let r2 = run(api, "");
    assert_eq!(r2["state"], "kept", "{r2}");
    assert_eq!(r2["current"], cand1);
    assert_eq!(r2["new"].as_i64().unwrap(), flipped.len() as i64);
    assert!(
        r2["candidate_score"].as_f64().unwrap() < r2["current_score"].as_f64().unwrap(),
        "{r2}"
    );
    assert_eq!(
        r2["version"], 2,
        "each turn freezes the version it learnt from"
    );
    assert_eq!(
        crate::learn::in_use(&home, Kind::Face).as_deref(),
        Some(cand1.as_str()),
        "a worse adapter never switches"
    );
    // ... the owner puts their answers right again
    for a in &flipped {
        let right = if a.same {
            same::Answer::Same
        } else {
            same::Answer::NotSame
        };
        same::answer(&st, a.id, Some(right), "test").unwrap();
    }

    // roll back: the model as it is, in use again; nothing more to roll back
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/rollback",
        &[("kind", "face")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "rolled_back");
    assert_eq!(crate::learn::in_use(&home, Kind::Face), None);
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/rollback",
        &[("kind", "face")],
        &[],
        "",
    );
    assert_eq!(s, 400, "{v}");

    // the owner lets a better adapter switch by itself: more corrections, a turn, used at once
    let (s, v) = call(
        api,
        "PUT /api/learning/{kind}",
        &[("kind", "face")],
        &[],
        r#"{"switch": "auto"}"#,
    );
    assert_eq!(s, 200, "{v}");
    let (s, v) = call(
        api,
        "PUT /api/learning/{kind}",
        &[("kind", "face")],
        &[],
        r#"{"switch": "sometimes"}"#,
    );
    assert_eq!(s, 400, "{v}");
    assert_eq!(
        demo::answer_waiting(&st, Kind::Face, 30, &judge).unwrap(),
        30
    );
    let r3 = run(api, "");
    assert_eq!(r3["state"], "switched", "{r3}");
    assert_eq!(r3["decided_by"], "auto");
    assert_eq!(r3["current"], "");
    let cand3 = r3["candidate"].as_str().unwrap().to_string();
    assert_eq!(
        crate::learn::in_use(&home, Kind::Face).as_deref(),
        Some(cand3.as_str())
    );

    // the loop by itself: off until turned on; on, it waits for `every` new corrections
    let none = crate::learn::tick(&st, &home, Some(api)).unwrap();
    assert!(
        none.is_empty(),
        "a loop the owner didn't turn on never runs"
    );
    let (s, _) = call(
        api,
        "PUT /api/learning/{kind}",
        &[("kind", "face")],
        &[],
        r#"{"auto": true, "every": 10, "runs_a_day": 4}"#,
    );
    assert_eq!(s, 200);
    assert_eq!(demo::answer_waiting(&st, Kind::Face, 5, &judge).unwrap(), 5);
    assert!(
        crate::learn::tick(&st, &home, Some(api))
            .unwrap()
            .is_empty()
    );
    let (_, v) = call(api, "GET /api/learning", &[], &[], "");
    assert_eq!(loop_of(&v, "face")["next"], "after 5 more corrections");
    assert_eq!(demo::answer_waiting(&st, Kind::Face, 5, &judge).unwrap(), 5);
    let ran = crate::learn::tick(&st, &home, Some(api)).unwrap();
    assert_eq!(ran.len(), 1);
    assert_eq!(ran[0].why, "auto");
    assert!(ran[0].candidate.is_some(), "{:?}", ran[0]);

    // the budget: four trainings today, so the next turn stops and says why
    let r = run(api, r#"{"again": true}"#);
    assert_eq!(r["state"], "stopped", "{r}");
    assert!(r["note"].as_str().unwrap().contains("budget"), "{r}");
    assert!(r["candidate"].is_null());

    // the history, newest first, each run with its numbers
    let (s, v) = call(
        api,
        "GET /api/learning/{kind}",
        &[("kind", "face")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    let states: Vec<&str> = v["runs"]
        .as_array()
        .unwrap()
        .iter()
        .map(|r| r["state"].as_str().unwrap())
        .collect();
    assert_eq!(states[0], "stopped");
    assert!(states.contains(&"rolled_back"), "{states:?}");
    assert!(states.contains(&"kept"), "{states:?}");
    assert!(states.contains(&"switched"), "{states:?}");

    // the other kinds: no prints here, nothing to learn from yet
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/run",
        &[("kind", "picture")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "needs_corrections");
    let (s, _) = call(
        api,
        "POST /api/learning/{kind}/run",
        &[("kind", "speech")],
        &[],
        "",
    );
    assert_eq!(s, 400);
}

/// The demo's seeder: a home with no faces gets invented ones and answers, enough for a first turn; a home with
/// faces is left alone.
#[test]
fn the_demo_seeder_fills_only_an_empty_home() {
    let h = fixture("learn-demo").unwrap();
    let api = &h.api;
    let (s, v) = call(
        api,
        "POST /api/learning/demo",
        &[],
        &[],
        r#"{"kind": "face"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["faces"], 48);
    assert_eq!(v["answered"], 100);
    let (s, v) = call(
        api,
        "POST /api/learning/demo",
        &[],
        &[],
        r#"{"kind": "face"}"#,
    );
    assert_eq!(s, 400, "{v}");
    let r = run(api, "");
    assert_eq!(r["state"], "waiting", "{r}");
    assert!(r["gain"].as_f64().unwrap() > 0.01, "{r}");
}
