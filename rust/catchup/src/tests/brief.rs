//! From conversations to what to know before you see someone.

use serde_json::{Value, json};

use super::{call, home, person, run, talk};
use crate::brief::{been_long, everyone, person_json, usual, who};
use crate::when::Day;
use crate::{closer, read, schema};

fn day(s: &str) -> Day {
    Day::parse(s).unwrap()
}

fn texts(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["text"].as_str())
        .collect()
}

#[test]
fn a_persons_catch_up() {
    let h = home("Alex");
    let st = h.api.store().unwrap();
    for n in ["Alex", "Maya", "Tom"] {
        person(&st, n);
    }
    let first = talk(
        &st,
        "2026-12-14",
        &[
            ("Alex", "I'll send you the photos from your party tomorrow."),
            (
                "Maya",
                "Lovely. And I'll bring your drill back on Saturday.",
            ),
            ("Maya", "My daughter's driving test is on Friday."),
            ("Maya", "Could you call my brother about the car?"),
            ("Alex", "Sure, no problem."),
        ],
    );
    // Maya with someone else: not the owner's to know, or to keep
    talk(
        &st,
        "2026-12-15",
        &[
            ("Maya", "I'll send you the invoice tomorrow."),
            ("Tom", "Thanks."),
        ],
    );
    let (n, found) = read::catch_up(&st, &|_, _| true).unwrap();
    assert!(n >= 2 && found >= 5, "{n} {found}");
    assert_eq!(read::catch_up(&st, &|_, _| true).unwrap().0, 0, "read once");
    assert_eq!(read::waiting(&st).unwrap(), 0);

    let w = who(&st, &["Alex".into()]).unwrap();
    let v = person_json(&st, &w, "maya", day("2026-12-16"), false).unwrap();
    assert_eq!(
        texts(&v["mine"]),
        [
            "Send Maya the photos from their party",
            "Call Maya’s brother about the car"
        ]
    );
    assert_eq!(texts(&v["theirs"]), ["Bring your drill back"]);
    assert_eq!(
        texts(&v["news"]),
        ["Their daughter’s driving test is coming up"]
    );
    assert_eq!(
        (
            v["mine"][0]["recording"].as_i64(),
            v["mine"][0]["t"].as_f64()
        ),
        (Some(first), Some(0.0))
    );
    assert_eq!(
        (v["mine"][0]["due"].as_str(), v["mine"][0]["late"].as_bool()),
        (Some("2026-12-15"), Some(true))
    );
    assert_eq!(v["talks"].as_array().unwrap().len(), 1);
    assert_eq!(v["since"], 2);

    // after the day: how did it go; long after: nothing
    let v = person_json(&st, &w, "Maya", day("2026-12-20"), false).unwrap();
    assert_eq!(
        texts(&v["news"]),
        ["How did their daughter’s driving test go?"]
    );
    let v = person_json(&st, &w, "Maya", day("2027-06-01"), false).unwrap();
    assert_eq!(
        (
            v["news"].as_array().unwrap().len(),
            v["mine"].as_array().unwrap().len(),
            v["older"].as_i64()
        ),
        (0, 0, Some(4))
    );

    // Tom is no one the owner talks with
    let all = everyone(&st, &w, day("2026-12-16")).unwrap();
    let names: Vec<_> = all
        .as_array()
        .unwrap()
        .iter()
        .filter_map(|p| p["name"].as_str())
        .collect();
    assert_eq!(names, ["Maya"]);
    assert_eq!(
        (all[0]["why"].as_str(), all[0]["first"]["side"].as_str()),
        (Some("keep"), Some("mine"))
    );

    // said later that it's done: a hint, never a tick
    talk(
        &st,
        "2026-12-17",
        &[
            ("Alex", "I sent you the photos, did you get them?"),
            ("Maya", "I did!"),
        ],
    );
    let v = person_json(&st, &w, "Maya", day("2026-12-18"), false).unwrap();
    assert_eq!(
        v["mine"][0]["maybe_done"]["quote"],
        "I sent you the photos, did you get them?"
    );
    assert_eq!(v["mine"][1]["maybe_done"], Value::Null);
}

#[test]
fn the_owner_decides() {
    let h = home("Alex");
    let st = h.api.store().unwrap();
    for n in ["Alex", "Maya"] {
        person(&st, n);
    }
    let today = crate::store::today(&st).unwrap().text();
    let m = talk(
        &st,
        &today,
        &[
            ("Alex", "I'll send you the photos."),
            ("Maya", "Great, I'll pay you back on Monday."),
        ],
    );
    assert_eq!(
        call(&h, "GET /api/catch-up", &[], "").1["waiting"]
            .as_i64()
            .map(|n| n > 0),
        Some(true)
    );
    assert!(!schema::here(&st).unwrap(), "looking makes no tables");
    assert_eq!(
        call(&h, "POST /api/catch-up/read", &[], r#"{"wait": true}"#).0,
        200
    );
    let maya = |older: &str| {
        call(
            &h,
            "GET /api/catch-up/person/{name}",
            &[("name", "Maya")],
            older,
        )
        .1
    };
    let v = maya("");
    let id = v["mine"][0]["id"].as_i64().unwrap().to_string();
    assert_eq!(
        call(
            &h,
            "PATCH /api/catch-up/items/{id}",
            &[("id", &id)],
            r#"{"state": "done"}"#
        )
        .0,
        200
    );
    let v = maya("");
    assert_eq!(
        (v["mine"].as_array().unwrap().len(), texts(&v["done"])),
        (0, vec!["Send Maya the photos"])
    );

    // the line corrected elsewhere: read again, and what's done stays done
    run(
        &st,
        "UPDATE segments SET text = 'Great, I will pay you back on Tuesday.' WHERE media_id = ? AND idx = 1",
        &[pycompat::Py::Int(m.into())],
    );
    assert_eq!(read::one(&st, m).unwrap(), Some(1));
    assert_eq!(read::one(&st, m).unwrap(), None);
    let v = maya("");
    assert_eq!(
        (
            v["mine"].as_array().unwrap().len(),
            v["done"].as_array().unwrap().len()
        ),
        (0, 1)
    );
    assert_eq!(texts(&v["theirs"]), ["Pay you back"]);

    // one the owner writes
    let (s, v) = call(
        &h,
        "POST /api/catch-up/items",
        &[],
        r#"{"person": "Maya", "side": "mine", "text": "Lend  her the tent", "due": "2030-01-02"}"#,
    );
    assert_eq!((s, texts(&v["mine"])), (200, vec!["Lend her the tent"]));
    let id = v["mine"][0]["id"].as_i64().unwrap().to_string();
    assert_eq!(
        call(&h, "DELETE /api/catch-up/items/{id}", &[("id", &id)], "").0,
        200
    );
    let id = v["theirs"][0]["id"].as_i64().unwrap().to_string();
    assert_ne!(
        call(&h, "DELETE /api/catch-up/items/{id}", &[("id", &id)], "").0,
        200,
        "found ones are set aside, not deleted"
    );
    for bad in [
        r#"{"person": "Maya", "text": "x"}"#,
        r#"{"person": "Nobody", "side": "mine", "text": "x"}"#,
        r#"{"person": "Maya", "side": "mine", "text": " "}"#,
        r#"{"person": "Maya", "side": "mine", "text": "x", "due": "soon"}"#,
    ] {
        assert!(
            call(&h, "POST /api/catch-up/items", &[], bad).0 >= 400,
            "{bad}"
        );
    }

    // never bring them up
    assert_eq!(
        call(
            &h,
            "PUT /api/catch-up/person/{name}",
            &[("name", "Maya")],
            r#"{"every": 0}"#
        )
        .1["every"],
        0
    );
    assert_eq!(
        call(&h, "GET /api/catch-up", &[], "").1["people"][0]["why"],
        Value::Null
    );
    assert_eq!(
        call(
            &h,
            "PUT /api/catch-up/person/{name}",
            &[("name", "Maya")],
            r#"{"every": null}"#
        )
        .1["every"],
        Value::Null
    );
}

#[test]
fn asks_who_the_owner_is() {
    let h = home("");
    let v = call(&h, "GET /api/catch-up", &[], "").1;
    assert_eq!(
        (
            v["me_known"].as_bool(),
            v["people"].as_array().unwrap().len()
        ),
        (Some(false), 0)
    );
    assert!(!v["me_maybe"].as_array().unwrap().is_empty());
}

#[test]
fn how_long_is_long() {
    let d: Vec<Day> = [0, 7, 14, 14, 21, 60].into_iter().map(Day).collect();
    for t in [
        "send it tomorrow",
        "send it by the end of the week",
        "send it later this month",
        "send it on Friday morning",
        "send it before the weekend",
    ] {
        assert_eq!(crate::brief::undated(t).as_deref(), Some("send it"), "{t}");
    }
    assert_eq!(usual(&d), Some(7));
    assert_eq!(usual(&d[..4]), None);
    assert!(been_long(15, Some(7), None) && !been_long(14, Some(7), None));
    assert!(!been_long(50, Some(30), None) && been_long(61, Some(30), None));
    assert!(
        !been_long(400, Some(7), None),
        "gone for good, or a reason: not brought up"
    );
    assert!(been_long(400, None, Some(30)) && !been_long(20, Some(7), Some(30)));
    assert!(!been_long(400, Some(7), Some(0)) && !been_long(400, None, None));
}

#[test]
fn a_model_only_adds_what_is_said() {
    let h = home("Alex");
    let st = h.api.store().unwrap();
    for n in ["Alex", "Maya"] {
        person(&st, n);
    }
    let m = talk(
        &st,
        "2026-12-14",
        &[
            ("Alex", "I'll send you the photos."),
            (
                "Maya",
                "Leave the tickets with me, they'll be on your desk by Friday.",
            ),
            (
                "Maya",
                "We're trying for the school on the hill, they decide on Monday.",
            ),
        ],
    );
    let reply = json!({"items": [
        {"line": 0, "kind": "promise", "for": "Maya", "what": "Send Maya the photos", "quote": "I'll send you the photos"},
        {"line": 1, "kind": "promise", "for": "Alex", "what": "Get the tickets to Alex", "quote": "Leave the tickets with me"},
        {"line": "[2]", "kind": "ask", "what": "Whether they got the school place", "quote": "they decide on Monday"},
        {"line": 2, "kind": "ask", "what": "Their divorce", "quote": "we are getting divorced"},
        {"line": 99, "kind": "promise", "what": "x", "quote": "Leave the tickets with me"},
    ]})
    .to_string();
    let mut ask = |_: &str, user: &str| {
        assert!(user.contains("[1] Maya: Leave the tickets"));
        Ok(format!("```json\n{reply}\n```"))
    };
    assert_eq!(closer::one(&st, m, &mut ask, "stand-in").unwrap(), 3);
    let w = who(&st, &["Alex".into()]).unwrap();
    let v = person_json(&st, &w, "Maya", day("2026-12-15"), false).unwrap();
    assert_eq!(texts(&v["mine"]), ["Send Maya the photos"]);
    assert_eq!(texts(&v["theirs"]), ["Get the tickets to Alex"]);
    assert_eq!(v["theirs"][0]["due"], "2026-12-18");
    assert_eq!(texts(&v["news"]), ["Whether they got the school place"]);
    assert_eq!(
        read::one(&st, m).unwrap(),
        None,
        "the rules leave it be until its words change"
    );
}
