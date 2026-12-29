use pycompat::Py;
use serde_json::{Value, json};

use super::{Home, call, file, home, person, run};
use crate::days::parse;

fn put(h: &Home, body: Value) -> (u16, Value) {
    call(h, "POST /api/dates", &[], &body.to_string())
}

fn dates(h: &Home) -> Value {
    call(h, "GET /api/dates", &[], "").1
}

/// Today, moved by some days, as YYYY-MM-DD.
fn day(h: &Home, by: i64) -> String {
    let st = h.api.store().unwrap();
    let sql = "SELECT date(?, 'unixepoch', 'localtime', ?) AS d";
    let at = Py::Float(crate::store::now());
    let r = crate::store::all(&st, sql, &[at, Py::Str(format!("{by} days"))]).unwrap();
    r[0]["d"].as_str().unwrap().to_string()
}

#[test]
fn a_birthday_is_read_however_its_written() {
    for (s, d) in [
        ("1990-04-03", (Some(1990), 4, 3)),
        ("3 April 1990", (Some(1990), 4, 3)),
        ("April 3, 1990", (Some(1990), 4, 3)),
        ("03/04/1990", (Some(1990), 4, 3)),
        ("3 April", (None, 4, 3)),
        ("April 3", (None, 4, 3)),
        ("3/4", (None, 4, 3)),
        ("--04-03", (None, 4, 3)),
        ("29 Feb", (None, 2, 29)),
    ] {
        assert_eq!(parse(s), Some(d), "{s}");
    }
    for s in ["", "soon", "--13-01", "31 June", "1990"] {
        assert_eq!(parse(s), None, "{s}");
    }
}

#[test]
fn who_and_when_are_said_in_one_line() {
    let of = |s: &str| crate::days::said(s);
    let is = |a: &str, b: &str| Some((a.to_string(), b.to_string()));
    assert_eq!(
        of("Omar Rivers, 3 April 1990"),
        is("Omar Rivers", "3 April 1990")
    );
    assert_eq!(of("Omar 1990-04-03"), is("Omar", "1990-04-03"));
    assert_eq!(of("Bea Lake: April 3"), is("Bea Lake", "April 3"));
    for s in ["Omar Rivers", "3 April", "", "Omar someday"] {
        assert_eq!(of(s), None, "{s}");
    }
    let h = home("");
    let (s, v) = put(&h, json!({"line": "Omar Rivers, 3 April 1990"}));
    assert_eq!(
        (s, &v["person"], &v["date"]),
        (200, &json!("Omar Rivers"), &json!("1990-04-03"))
    );
    assert_eq!(put(&h, json!({"line": "Omar"})).0, 400);
}

#[test]
fn birthdays_are_kept_changed_and_taken_away() {
    let h = home("");
    assert_eq!(dates(&h)["items"], json!([]));
    let soon = day(&h, 5);
    let born = format!("2010{}", &soon[4..]);
    // (nobody's 2010 was a leap year)
    let born = if born.ends_with("02-29") {
        "2008-02-29".to_string()
    } else {
        born
    };
    let (s, v) = put(
        &h,
        json!({"person": "Omar Rivers", "date": born, "note": "Likes trains"}),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(
        (&v["in_days"], &v["title"], &v["remind"]),
        (&json!(5), &json!("Birthday"), &json!(7))
    );
    let turns = soon[..4].parse::<i64>().unwrap() - born[..4].parse::<i64>().unwrap();
    assert_eq!(v["turns"], json!(turns));
    let id = v["id"].to_string();
    // the person is in People now
    let st = h.api.store().unwrap();
    assert_eq!(
        crate::store::all(
            &st,
            "SELECT 1 AS x FROM voices WHERE name = 'Omar Rivers'",
            &[]
        )
        .unwrap()
        .len(),
        1
    );
    // a person has one birthday: said again, it's changed
    let (_, w) = put(&h, json!({"person": "omar rivers", "date": "3 April"}));
    assert_eq!(
        (w["id"].to_string(), &w["year"], &w["note"]),
        (id.clone(), &Value::Null, &json!("Likes trains"))
    );
    // and as many other days as they like
    let (s, v) = put(
        &h,
        json!({"person": "Omar Rivers", "kind": "other", "name": "First day at school", "date": "2015-02-01"}),
    );
    assert_eq!(
        (s, &v["title"]),
        (200, &json!("First day at school")),
        "{v}"
    );
    assert_eq!(dates(&h)["items"].as_array().unwrap().len(), 2);
    let (s, v) = call(
        &h,
        "PUT /api/dates/{id}",
        &[("id", &id)],
        r#"{"remind": -1, "note": ""}"#,
    );
    assert_eq!(
        (s, &v["remind"], &v["note"], &v["date"]),
        (200, &json!(-1), &Value::Null, &json!("--04-03"))
    );
    for bad in [
        json!({"date": "3 April"}),
        json!({"person": "Omar Rivers"}),
        json!({"person": "Omar Rivers", "date": "someday"}),
        json!({"person": "Omar Rivers", "date": "2200-01-01"}),
        json!({"person": "Omar Rivers", "kind": "other", "date": "3 April"}),
        json!({"person": "Omar Rivers", "kind": "nameday", "date": "3 April"}),
        json!({"person": "Omar Rivers", "date": "3 April", "remind": 900}),
    ] {
        assert_eq!(put(&h, bad.clone()).0, 400, "{bad}");
    }
    let (s, was) = call(&h, "DELETE /api/dates/{id}", &[("id", &id)], "");
    assert_eq!((s, &was["person"]), (200, &json!("Omar Rivers")));
    assert_eq!(call(&h, "GET /api/dates/{id}", &[("id", &id)], "").0, 404);
    // put back with what the answer said
    assert_eq!(put(&h, was).0, 200);
}

#[test]
fn a_birthday_on_a_document_is_asked_about_never_kept_by_itself() {
    let h = home("");
    let st = h.api.store().unwrap();
    person(&st, "Omar Rivers");
    let f = file(
        &st,
        "document",
        "a.pdf",
        "BIRTH CERTIFICATE\nName: Omar Rivers\nDate of birth: 4 May 2015",
    );
    call(
        &h,
        "PUT /api/papers/{id}",
        &[("id", &f.to_string())],
        r#"{"people": ["Omar Rivers"]}"#,
    );
    let v = dates(&h);
    assert_eq!(v["items"], json!([]));
    assert_eq!(
        (&v["suggested"][0]["person"], &v["suggested"][0]["date"]),
        (&json!("Omar Rivers"), &json!("2015-05-04")),
        "{v}"
    );
    let no = r#"{"person": "Omar Rivers", "date": "2015-05-04"}"#;
    assert_eq!(call(&h, "POST /api/dates/no", &[], no).0, 200);
    assert_eq!(dates(&h)["suggested"], json!([]));
}

#[test]
fn a_day_is_told_once_before_and_once_on_the_day() {
    let h = home("");
    let st = h.api.store().unwrap();
    let on = |by: i64| format!("--{}", &day(&h, by)[5..]);
    put(&h, json!({"person": "Omar Rivers", "date": on(5)}));
    put(&h, json!({"person": "Amna Rivers", "date": on(40)}));
    put(&h, json!({"person": "Bea Lakes", "date": on(0)}));
    put(
        &h,
        json!({"person": "Sam Rivers", "date": on(1), "remind": -1}),
    );
    let titles = |v: Vec<Value>| {
        v.iter()
            .map(|x| x["title"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(
        titles(crate::days::due(&st).unwrap()),
        [
            "Omar Rivers’ birthday is in 5 days",
            "Bea Lakes’ birthday is today"
        ]
    );
    assert!(crate::days::due(&st).unwrap().is_empty());
    // told a week before, then again on the day
    run(
        &st,
        "UPDATE person_dates SET month = ?, day = ? WHERE id = 1",
        &[
            crate::store::i(on(0)[2..4].parse().unwrap()),
            crate::store::i(on(0)[5..].parse().unwrap()),
        ],
    );
    assert_eq!(
        titles(crate::days::due(&st).unwrap()),
        ["Omar Rivers’ birthday is today"]
    );
}

#[test]
fn merging_two_people_keeps_the_birthday() {
    let h = home("");
    let st = h.api.store().unwrap();
    put(&h, json!({"person": "Omar", "date": "3 April"}));
    person(&st, "Omar Rivers");
    fusion_catalogue::people::prepare(&st, "Omar", "Omar Rivers").unwrap();
    st.rename_voice("Omar", "Omar Rivers").unwrap();
    assert_eq!(dates(&h)["items"][0]["person"], "Omar Rivers");
}
