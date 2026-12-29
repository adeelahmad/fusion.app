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
    // (another test may have given Ask a teacher)
    assert!(v["loops"].as_array().unwrap().len() >= 7);
    let face = loop_of(&v, "face");
    assert_eq!(face["corrections"], 0);
    assert!(face["in_use"].is_null());
    assert_eq!(face["settings"]["switch"], "ask");
    assert_eq!(
        face["settings"]["auto"], true,
        "the local loops run by themselves"
    );
    assert_eq!(
        loop_of(&v, "cheap")["settings"]["auto"],
        false,
        "the paid one doesn't"
    );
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

    // the loop by itself: on, it waits for `every` new corrections (or any after `days`)
    let none = crate::learn::tick(&st, &home, Some(api)).unwrap();
    assert!(none.is_empty(), "nothing new: no turn");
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
    assert!(
        loop_of(&v, "face")["next"]
            .as_str()
            .unwrap()
            .starts_with("after 5 more corrections"),
        "{v}"
    );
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
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/run",
        &[("kind", "speech")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "needs_corrections", "{v}");
    let (s, _) = call(
        api,
        "POST /api/learning/{kind}/run",
        &[("kind", "nothing")],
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

fn run_kind(api: &std::sync::Arc<fusion_reads::api::Api>, kind: &str, body: &str) -> Value {
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/run",
        &[("kind", kind)],
        &[],
        body,
    );
    assert_eq!(s, 200, "{v}");
    v
}

/// Search by meaning's loop: the owner's passage answers frozen in `similar-passages`, an adapter trained and judged
/// against the one in use, used, rolled back; then reranking's loop on picks of the passage that answers.
#[test]
fn meaning_and_reranking_learn_judge_switch_and_roll_back() {
    let h = fixture("learn-meaning").unwrap();
    let api = &h.api;
    let home = h.home();
    super::flow::index(&h);
    let st = api.store().unwrap();

    let r = run_kind(api, "meaning", "");
    assert_eq!(r["state"], "needs_corrections", "{r}");
    assert!(r["note"].as_str().unwrap().contains("Passages"), "{r}");

    super::flow::answers(&st, 120);
    let r1 = run_kind(api, "meaning", r#"{"steps": 60}"#);
    assert!(r1["state"] == "waiting" || r1["state"] == "kept", "{r1}");
    assert_eq!(r1["corrections"], 120);
    assert_eq!(r1["dataset"], "similar-passages");
    // (these invented passages are of no recording, so `similar-passages` has no rows of them to freeze)
    let cand = r1["candidate"].as_str().unwrap().to_string();
    assert!(r1["base_score"].as_f64().is_some(), "{r1}");
    assert_eq!(r1["current_score"], r1["base_score"], "{r1}");
    assert!(r1["candidate_score"].as_f64().is_some(), "{r1}");
    assert!(crate::learn::in_use(&home, crate::learn::Loop::Meaning).is_none());

    // the owner uses it: search by meaning's adapter is the new one
    let id = r1["id"].as_i64().unwrap().to_string();
    let (s, v) = call(
        api,
        "POST /api/learning/runs/{id}/switch",
        &[("id", &id)],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["state"], "switched");
    let (_, t) = call(api, "GET /api/tune", &[], &[], "");
    assert_eq!(t["adapter"], cand.as_str(), "{t}");

    // nothing new: no turn by itself
    assert!(
        crate::learn::tick(&st, &home, Some(api))
            .unwrap()
            .iter()
            .all(|r| r.kind != "meaning")
    );

    // roll back: the model as it is again
    let (s, v) = call(
        api,
        "POST /api/learning/{kind}/rollback",
        &[("kind", "meaning")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{v}");
    let (_, t) = call(api, "GET /api/tune", &[], &[], "");
    assert!(t["adapter"].is_null(), "{t}");

    // reranking: no picks yet
    let r = run_kind(api, "rerank", "");
    assert_eq!(r["state"], "needs_corrections", "{r}");

    // picks: a question about one thing, five passages shown, the one about the same thing picked
    st.with(|db| {
        db.executescript(
            "CREATE TABLE IF NOT EXISTS facts_ranks (id INTEGER PRIMARY KEY AUTOINCREMENT, question_id INTEGER, \
             query TEXT NOT NULL, answer TEXT, candidates TEXT NOT NULL, picked INTEGER, state TEXT NOT NULL \
             DEFAULT 'waiting', model TEXT NOT NULL, version INTEGER NOT NULL DEFAULT 1, created REAL NOT NULL, \
             updated REAL NOT NULL);",
        )
    })
    .unwrap();
    let things = [
        ["cricket", "wicket", "bowler", "match"],
        ["invoice", "payment", "bank", "transfer"],
        ["launch", "party", "stage", "guests"],
        ["server", "deploy", "rust", "binary"],
        ["garden", "roses", "soil", "water"],
    ];
    let mut rng = fastrand::Rng::with_seed(5);
    for k in 0..90 {
        let t = rng.usize(..5);
        let query = format!(
            "which {} {} question {k}",
            things[t][0],
            things[t][rng.usize(1..4)]
        );
        let mut order: Vec<usize> = (0..5).collect();
        rng.shuffle(&mut order);
        let cands: Vec<Value> = order
            .iter()
            .enumerate()
            .map(|(i, &u)| {
                json!({"ref": format!("m950:{k}-{i}"), "text": format!("{} {} today {}", things[u][rng.usize(..4)],
                       things[u][rng.usize(..4)], things[u][rng.usize(..4)]), "own": false, "score": 0.0})
            })
            .collect();
        let picked = order.iter().position(|&u| u == t).unwrap() as i64;
        st.with(|db| {
            db.execute(
                "INSERT INTO facts_ranks(query, candidates, picked, state, model, created, updated) \
                 VALUES (?, ?, ?, 'answered', 'm', 0, 0)",
                &[
                    pycompat::Py::Str(query),
                    pycompat::Py::Str(json!(cands).to_string()),
                    pycompat::Py::Int(picked.into()),
                ],
            )
        })
        .unwrap();
    }
    let r2 = run_kind(api, "rerank", r#"{"steps": 60}"#);
    assert!(r2["state"] == "waiting" || r2["state"] == "kept", "{r2}");
    assert_eq!(r2["corrections"], 90);
    let (b, c) = (
        r2["base_score"].as_f64().unwrap(),
        r2["candidate_score"].as_f64().unwrap(),
    );
    assert!((0.0..=1.0).contains(&b) && (0.0..=1.0).contains(&c), "{r2}");
    assert!(
        r2["candidate"].as_str().unwrap().starts_with("similar-"),
        "{r2}"
    );
}

/// The cheap model's loop: off by default (it costs money); turned on with the cheap model off, it says what to set
/// up, and the tick then rests it for a day.
#[test]
fn the_cheap_model_loop_says_what_it_needs_and_rests() {
    let h = fixture("learn-cheap").unwrap();
    let api = &h.api;
    let home = h.home();
    let st = api.store().unwrap();
    // a pick (any row will do for the count)
    st.with(|db| {
        db.executescript(
            "CREATE TABLE IF NOT EXISTS prefer_picks (id INTEGER PRIMARY KEY AUTOINCREMENT, prompt_id INTEGER NOT \
             NULL, chosen_id INTEGER NOT NULL, rejected_id INTEGER, edited_from INTEGER, shown TEXT NOT NULL, rows \
             TEXT, via TEXT NOT NULL, at REAL NOT NULL); INSERT INTO prefer_picks(prompt_id, chosen_id, shown, via, \
             at) VALUES (1, 1, '[]', 'api', 0);",
        )
    })
    .unwrap();
    assert!(
        crate::learn::tick(&st, &home, Some(api))
            .unwrap()
            .iter()
            .all(|r| r.kind != "cheap"),
        "off: never by itself"
    );
    let (s, v) = call(
        api,
        "PUT /api/learning/{kind}",
        &[("kind", "cheap")],
        &[],
        r#"{"auto": true, "every": 1, "days": 3, "where": "plugin:openai"}"#,
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["settings"]["days"], 3);
    assert_eq!(v["settings"]["where"], "plugin:openai");
    let ran = crate::learn::tick(&st, &home, Some(api)).unwrap();
    let cheap: Vec<_> = ran.iter().filter(|r| r.kind == "cheap").collect();
    assert_eq!(cheap.len(), 1, "{ran:?}");
    assert_eq!(cheap[0].state, "needs_setup");
    assert!(
        cheap[0].note.as_deref().unwrap().contains("Cheap model"),
        "{:?}",
        cheap[0]
    );
    // the same corrections: it rests rather than saying so every ten minutes
    assert!(
        crate::learn::tick(&st, &home, Some(api))
            .unwrap()
            .iter()
            .all(|r| r.kind != "cheap")
    );
    let (s, _) = call(
        api,
        "PUT /api/learning/{kind}",
        &[("kind", "cheap")],
        &[],
        r#"{"where": "ftp://nowhere"}"#,
    );
    assert_eq!(s, 400);
}

#[test]
fn answer_overlap_is_squad_f1() {
    use crate::learn::more::f1;
    assert!((f1("The bank transfer", "bank transfer") - 0.8).abs() < 1e-9);
    assert_eq!(f1("", ""), 1.0);
    assert_eq!(f1("cricket", "invoice"), 0.0);
}
