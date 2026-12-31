use pycompat::Py;
use serde_json::{Value, json};

use super::{Home, call, file, home, person, run};
use crate::hidden;

const REPORT: &str = "Hillview Primary School\nReport Card\nStudent: Omar Rivers\nTerm: 2";
fn passport(number: &str, expires: &str) -> String {
    format!(
        "PASSPORT\nName: Ann Rivers\nPassport No: {number}\nNationality: Utopian\nPlace of birth: Utopia\nDate of expiry: {expires}"
    )
}

fn people(h: &Home) {
    let st = h.api.store().unwrap();
    for n in ["Ann Rivers", "Omar Rivers", "Sam Rivers"] {
        person(&st, n);
    }
}

fn look(h: &Home) -> Value {
    let (s, v) = call(h, "POST /api/papers/look", &[], r#"{"wait": true}"#);
    assert_eq!(s, 200, "{v}");
    v
}

fn papers(h: &Home, q: &[(&str, &str)]) -> Value {
    let req = fusion_reads::api::Request {
        method: "GET".into(),
        query: q
            .iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect(),
        ..Default::default()
    };
    match fusion_reads::api::handle(&h.api, "GET /api/papers", &req).unwrap() {
        fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(&body),
        _ => Value::Null,
    }
}

#[test]
fn reading_makes_no_tables() {
    let h = home("Sam Rivers");
    assert_eq!(papers(&h, &[])["filed"], 0);
    let (s, v) = call(&h, "GET /api/family", &[], "");
    assert_eq!((s, &v["ties"]), (200, &json!([])));
    assert!(!crate::schema::here(&h.api.store().unwrap()).unwrap());
}

#[test]
fn a_result_card_is_suggested_and_filed_only_with_a_tap() {
    let h = home("Sam Rivers");
    people(&h);
    let st = h.api.store().unwrap();
    let id = file(&st, "document", "card.pdf", REPORT).to_string();
    file(&st, "document", "notes.txt", "Buy milk");
    let mine = file(
        &st,
        "document",
        "power.pdf",
        "Tax invoice\nInvoice number: 4411\nBill to: Sam Rivers",
    );
    assert_eq!(
        look(&h)["waiting"],
        1,
        "the owner's own invoices aren't brought up: {mine}"
    );
    let w = papers(&h, &[("state", "waiting")]);
    let p = &w["items"][0];
    assert_eq!(p["people"], json!(["Omar Rivers"]));
    assert_eq!(
        (&p["type"], &p["section"]),
        (&json!("report_card"), &json!("education"))
    );
    assert!(p["why"].as_str().unwrap().contains("report card"));
    // not anyone's until the tap
    let about = || {
        crate::store::all(&st, "SELECT voice_id FROM resource_people", &[])
            .unwrap()
            .len()
    };
    assert_eq!(about(), 0);
    let (s, v) = call(
        &h,
        "POST /api/papers/{id}/state",
        &[("id", &id)],
        r#"{"state": "filed"}"#,
    );
    assert_eq!((s, &v["state"], about()), (200, &json!("filed"), 1));
    assert_eq!(
        papers(&h, &[("person", "omar rivers")])["items"]
            .as_array()
            .unwrap()
            .len(),
        1
    );
    assert_eq!(papers(&h, &[("person", "Ann Rivers")])["filed"], 0);
    // taken back, then left out: not suggested again
    call(
        &h,
        "POST /api/papers/{id}/state",
        &[("id", &id)],
        r#"{"state": "waiting"}"#,
    );
    assert_eq!(about(), 0);
    call(
        &h,
        "POST /api/papers/{id}/state",
        &[("id", &id)],
        r#"{"state": "no"}"#,
    );
    assert_eq!(look(&h)["waiting"], 0);
    call(
        &h,
        "POST /api/papers/{id}/state",
        &[("id", &id)],
        r#"{"state": "filed"}"#,
    );
    assert_eq!(
        papers(&h, &[])["items"][0]["people"],
        json!(["Omar Rivers"])
    );
}

#[test]
fn hidden_values_come_only_when_asked() {
    let h = home("");
    people(&h);
    let st = h.api.store().unwrap();
    let id = file(
        &st,
        "document",
        "a.pdf",
        &passport("XA1234567", "25 Dec 2040"),
    )
    .to_string();
    let p = [("id", id.as_str())];
    let (_, v) = call(&h, "GET /api/papers/{id}", &p, "");
    assert_eq!((&v["state"], &v["type"]), (&json!(""), &json!("passport")));
    let body = json!({
        "people": ["Ann Rivers", "Sam Rivers"],
        "fields": [{"key": "number", "label": "Number"}, {"key": "expires", "label": "Expires", "value": "25/12/2040"},
                   {"label": "Kept in", "value": "the blue folder"}],
    });
    let (s, v) = call(&h, "PUT /api/papers/{id}", &p, &body.to_string());
    assert_eq!(s, 200, "{v}");
    let all = papers(&h, &[]).to_string() + &v.to_string();
    assert!(!all.contains("XA1234567"), "{all}");
    assert!(all.contains("the blue folder") && all.contains("2040-12-25"));
    let (_, v) = call(&h, "POST /api/papers/{id}/show", &p, "");
    assert_eq!(v["values"], json!({"number": "XA1234567"}));
    // kept through a change that doesn't touch it
    call(
        &h,
        "PUT /api/papers/{id}",
        &p,
        r#"{"note": "renewed", "fields": [{"key": "number", "label": "Passport number"}]}"#,
    );
    let (_, v) = call(&h, "POST /api/papers/{id}/show", &p, "");
    assert_eq!(v["values"]["number"], "XA1234567");
    // masked wherever it's written, however it's spaced; not once the owner stops hiding it
    crate::api::guard(&h.api);
    let said = "the one ending: xa 123-4567 ok";
    assert_eq!(hidden::mask(said).unwrap(), "the one ending: [hidden] ok");
    // (on the owner's phone, only what they keep hidden)
    let both = "Passport no: XA1234567, account number: 12345678";
    assert_eq!(
        hidden::mask_kept(both).unwrap(),
        "Passport no: [hidden], account number: 12345678"
    );
    assert!(hidden::stays(id.parse().unwrap()));
    let blind = r#"{"fields": [{"key": "number", "label": "Number", "hidden": false}]}"#;
    assert_eq!(call(&h, "PUT /api/papers/{id}", &p, blind).0, 400);
    let knowing = r#"{"fields": [{"key": "number", "label": "Number", "value": "XA1234567", "hidden": false}]}"#;
    call(&h, "PUT /api/papers/{id}", &p, knowing);
    assert_eq!(hidden::mask(said), None);
    assert_eq!(hidden::mask("Passport no: XA1234567"), None);
    assert!(!hidden::stays(id.parse().unwrap()));
}

#[test]
fn a_file_in_the_trash_is_no_document_until_it_is_back() {
    let h = home("");
    people(&h);
    let st = h.api.store().unwrap();
    let id = file(
        &st,
        "document",
        "a.pdf",
        &passport("XA1111111", "1 Jan 2027"),
    )
    .to_string();
    let (s, v) = call(
        &h,
        "PUT /api/papers/{id}",
        &[("id", id.as_str())],
        r#"{"people": ["Ann Rivers"]}"#,
    );
    assert_eq!(s, 200, "{v}");
    let shown = || {
        crate::store::list(&st, &crate::store::Filter::default())
            .unwrap()
            .len()
    };
    let state = |to: &str| {
        run(
            &st,
            "UPDATE resources SET state = ? WHERE id = ?",
            &[Py::Str(to.into()), Py::Str(id.clone())],
        );
    };
    assert_eq!(shown(), 1);
    state("trashed");
    assert_eq!(shown(), 0);
    state("ok");
    assert_eq!(shown(), 1);
}

#[test]
fn a_new_passport_takes_the_old_ones_place() {
    let h = home("");
    people(&h);
    let st = h.api.store().unwrap();
    let old = file(
        &st,
        "document",
        "a.pdf",
        &passport("XA1111111", "1 Jan 2027"),
    )
    .to_string();
    let new = file(
        &st,
        "document",
        "b.pdf",
        &passport("XA2222222", "1 Jan 2036"),
    )
    .to_string();
    let other = file(
        &st,
        "image",
        "c.jpg",
        &passport("ZZ3333333", "1 Jan 2030").replace("Utopian", "Erewhonian"),
    )
    .to_string();
    let put = |id: &str| {
        let (s, v) = call(
            &h,
            "PUT /api/papers/{id}",
            &[("id", id)],
            r#"{"people": ["Ann Rivers"]}"#,
        );
        assert_eq!(s, 200, "{v}");
    };
    put(&old);
    let one = |id: &str| {
        papers(&h, &[])["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"].as_i64() == id.parse().ok())
            .cloned()
            .unwrap()
    };
    assert_eq!(one(&old)["old"], false);
    look(&h);
    let w = papers(&h, &[("state", "waiting")]);
    let takes = |id: &str| {
        w["items"]
            .as_array()
            .unwrap()
            .iter()
            .find(|p| p["id"].as_i64() == id.parse().ok())
            .unwrap()["replaces"]
            .clone()
    };
    assert_eq!(
        (&takes(&new)["ref"], &takes(&other)),
        (&json!(format!("x{old}")), &Value::Null)
    );
    // both at once; one that isn't there is said
    let body =
        json!({"state": "filed", "ids": [format!("x{new}"), format!("x{other}"), "x999999"]});
    let (_, v) = call(&h, "POST /api/papers/state", &[], &body.to_string());
    assert_eq!(
        (
            v["done"].as_array().unwrap().len(),
            v["failed"].as_array().unwrap().len()
        ),
        (2, 1)
    );
    assert_eq!(one(&old)["replaced_by"]["ref"], format!("x{new}"));
    assert_eq!(
        (&one(&new)["old"], &one(&other)["old"]),
        (&json!(false), &json!(false))
    );
    call(
        &h,
        "PUT /api/papers/{id}",
        &[("id", &old)],
        r#"{"old": false}"#,
    );
    assert_eq!(one(&old)["old"], false);
}

#[test]
fn what_expires_is_brought_up_once() {
    let h = home("");
    people(&h);
    let st = h.api.store().unwrap();
    let id = file(
        &st,
        "document",
        "a.pdf",
        &passport("XA1111111", "1 Jan 2020"),
    )
    .to_string();
    call(
        &h,
        "PUT /api/papers/{id}",
        &[("id", &id)],
        r#"{"people": ["Ann Rivers"]}"#,
    );
    let v = papers(&h, &[("due", "1")]);
    assert_eq!(
        (&v["due"], &v["items"][0]["status"]),
        (&json!(1), &json!("expired"))
    );
    call(
        &h,
        "POST /api/papers/{id}/state",
        &[("id", &id)],
        r#"{"seen": true}"#,
    );
    assert_eq!(papers(&h, &[("due", "1")])["items"], json!([]));
}

#[test]
fn sections_are_the_owners_to_name() {
    let h = home("");
    people(&h);
    let st = h.api.store().unwrap();
    let id = file(&st, "document", "a.pdf", REPORT).to_string();
    let p = [("id", id.as_str())];
    call(
        &h,
        "PUT /api/papers/{id}",
        &p,
        r#"{"people": ["Omar Rivers"], "section": "Utopia"}"#,
    );
    let own = |v: &Value| {
        v["sections"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|s| s["own"] == true)
            .cloned()
            .collect::<Vec<_>>()
    };
    assert_eq!(
        own(&papers(&h, &[])),
        [json!({"id": "Utopia", "name": "Utopia", "count": 1, "own": true})]
    );
    call(
        &h,
        "POST /api/papers/sections",
        &[],
        r#"{"from": "Utopia", "to": "Education"}"#,
    );
    assert!(own(&papers(&h, &[])).is_empty());
    // whose it is may be left out: a manual is nobody's
    let (s, v) = call(&h, "PUT /api/papers/{id}", &p, r#"{"people": []}"#);
    assert_eq!((s, &v["people"]), (200, &json!([])), "{v}");
    for state in ["no", "filed"] {
        let body = json!({"state": state}).to_string();
        let (s, v) = call(&h, "POST /api/papers/{id}/state", &p, &body);
        assert_eq!((s, v["state"].as_str()), (200, Some(state)), "{v}");
    }
    let (s, _) = call(
        &h,
        "PUT /api/papers/{id}",
        &[("id", "999999")],
        r#"{"people": ["Omar Rivers"]}"#,
    );
    assert_eq!(s, 404);
}

#[test]
fn an_email_that_brought_a_document_isnt_suggested_too() {
    let h = home("");
    people(&h);
    let st = h.api.store().unwrap();
    let mail = file(&st, "email", "Omar's report card", REPORT);
    let card = file(&st, "document", "card.pdf", REPORT);
    run(
        &st,
        "UPDATE resources SET parent_id = ?, part = 'att:0' WHERE id = ?",
        &[crate::store::i(mail), crate::store::i(card)],
    );
    look(&h);
    let w = papers(&h, &[("state", "waiting")]);
    assert_eq!(
        w["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|p| p["id"].as_i64().unwrap())
            .collect::<Vec<_>>(),
        [card]
    );
}

#[test]
fn a_file_just_added_is_found_by_its_name() {
    let h = home("Sam Rivers");
    people(&h);
    let st = h.api.store().unwrap();
    assert_eq!(
        papers(&h, &[("named", "scan.pdf")])["item"],
        Value::Null,
        "it isn't in the library yet"
    );
    file(
        &st,
        "document",
        "scan.pdf",
        &passport("EX1112223", "04 Mar 2031"),
    );
    let v = papers(&h, &[("named", "scan.pdf")]);
    assert_eq!(v["item"]["name"], "scan.pdf", "{v}");
    assert_eq!(v["item"]["kind"], "document", "{v}");
    assert!(!v.to_string().contains("EX1112223"), "{v}");
}

#[test]
fn a_payslip_added_by_hand_waits_though_nobody_on_it_is_known() {
    let h = home("");
    let st = h.api.store().unwrap();
    let id = file(
        &st,
        "document",
        "payslip_oct.pdf",
        "PAYSLIP\nEmployer: Northwind Boats Ltd\nEmployee: John Foo\nPay period: October 2026\nNet pay 3,981.20",
    );
    assert_eq!(
        look(&h)["waiting"],
        0,
        "one found by itself isn't brought up"
    );
    let (s, v) = call(
        &h,
        "POST /api/papers/look",
        &[],
        &json!({"id": id, "added": true}).to_string(),
    );
    assert_eq!((s, &v["waiting"]), (200, &json!(1)), "{v}");
    // someone new in People has everything looked at again: it still waits
    person(&st, "Nora Bar");
    assert_eq!(look(&h)["waiting"], 1);
    assert_eq!(
        papers(&h, &[("state", "waiting")])["items"][0]["type"],
        "payslip"
    );
}
