use serde_json::{Value, json};

use super::{Home, call, file, home, person};

fn ok(h: &Home, route: &str, params: &[(&str, &str)], body: Value) -> Value {
    let (s, v) = call(h, route, params, &body.to_string());
    assert_eq!(s, 200, "{route} {body}: {v}");
    v
}

fn get(h: &Home) -> Value {
    call(h, "GET /api/papers/setup", &[], "").1
}

/// A call whose words are in its address.
fn away(h: &Home, route: &str, q: &[(&str, &str)]) -> (u16, Value) {
    let req = fusion_reads::api::Request {
        method: "DELETE".into(),
        query: q
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        ..Default::default()
    };
    let r = fusion_reads::api::handle(&h.api, route, &req)
        .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""));
    let v = match &r {
        fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (r.status(), v)
}

fn names(v: &Value) -> Vec<&str> {
    v["sections"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["removed"] != true)
        .map(|s| s["name"].as_str().unwrap())
        .collect()
}

fn kind<'a>(v: &'a Value, id: &str) -> &'a Value {
    v["types"]
        .as_array()
        .unwrap()
        .iter()
        .find(|k| k["id"] == id)
        .unwrap()
}

fn filed(h: &Home) -> Value {
    call(h, "GET /api/papers", &[], "").1
}

#[test]
fn reading_the_setup_makes_nothing() {
    let h = home("");
    assert_eq!(names(&get(&h)).len(), crate::cues::SECTIONS.len());
    let st = h.api.store().unwrap();
    assert!(!crate::schema::here(&st).unwrap());
    assert!(
        crate::days::list(&st, &Default::default())
            .unwrap()
            .is_empty()
    );
}

#[test]
fn sections_are_added_renamed_moved_and_taken_away() {
    let h = home("");
    let st = h.api.store().unwrap();
    person(&st, "Omar Rivers");
    let id = file(&st, "document", "a.pdf", "words").to_string();

    let v = ok(&h, "PUT /api/papers/sections", &[], json!({"name": "Pets"}));
    let pets = v["id"].as_str().unwrap().to_string();
    assert!(names(&v).contains(&"Pets"));
    // the same name twice is one section
    assert_eq!(
        call(&h, "PUT /api/papers/sections", &[], r#"{"name": "pets"}"#).0,
        400
    );
    assert_eq!(
        call(&h, "PUT /api/papers/sections", &[], r#"{"name": " "}"#).0,
        400
    );
    // one of Fusion's can be called something else, and is still found by its id
    ok(
        &h,
        "PUT /api/papers/sections",
        &[],
        json!({"id": "health", "name": "Doctors"}),
    );
    let p = ok(
        &h,
        "PUT /api/papers/{id}",
        &[("id", &id)],
        json!({"section": "Doctors", "people": ["Omar Rivers"]}),
    );
    assert_eq!(
        (&p["section"], &p["section_name"]),
        (&json!("health"), &json!("Doctors"))
    );

    let v = ok(
        &h,
        "PUT /api/papers/sections",
        &[],
        json!({"order": [pets, "health"]}),
    );
    assert_eq!(names(&v)[..3], ["Pets", "Doctors", "Identity"]);
    assert_eq!(
        call(
            &h,
            "PUT /api/papers/sections",
            &[],
            r#"{"order": ["nothing"]}"#
        )
        .0,
        404
    );

    let (s, v) = away(
        &h,
        "DELETE /api/papers/sections",
        &[("id", "health"), ("to", &pets)],
    );
    assert_eq!((s, &v["moved"]), (200, &json!(1)), "{v}");
    assert!(!names(&v).contains(&"Doctors"));
    // its kinds went with its documents
    assert_eq!(kind(&v, "vaccination")["section_name"], "Pets");
    assert_eq!(filed(&h)["items"][0]["section_name"], "Pets");
    // where the rest goes stays
    assert_eq!(
        away(&h, "DELETE /api/papers/sections", &[("id", "other")]).0,
        400
    );
    assert_eq!(
        away(&h, "DELETE /api/papers/sections", &[("id", "health")]).0,
        404
    );
    assert_eq!(
        away(
            &h,
            "DELETE /api/papers/sections",
            &[("id", &pets), ("to", "health")]
        )
        .0,
        400
    );
    // and one taken away can come back
    let v = ok(&h, "PUT /api/papers/sections", &[], json!({"id": "health"}));
    assert!(names(&v).contains(&"Doctors"));
}

#[test]
fn a_section_named_on_a_document_stays_when_its_last_one_goes() {
    let h = home("");
    let st = h.api.store().unwrap();
    let id = file(&st, "document", "a.pdf", "words").to_string();
    for s in ["Boat", "home"] {
        ok(
            &h,
            "PUT /api/papers/{id}",
            &[("id", &id)],
            json!({"section": s}),
        );
    }
    assert!(names(&get(&h)).contains(&"Boat"));
}

#[test]
fn a_kind_of_the_owners_is_recognised_and_read() {
    let h = home("");
    let st = h.api.store().unwrap();
    person(&st, "Omar Rivers");
    let v = ok(
        &h,
        "PUT /api/papers/types",
        &[],
        json!({"name": "Swimming certificate", "section": "Sport", "words": ["Swim School", "swim school"], "renews": true, "notice": 10,
            "fields": [{"label": "Name on it"}, {"label": "Coach"}, {"label": "Pool code", "kind": "id"}, {"label": "Valid until", "key": "expires"}]}),
    );
    let id = v["id"].as_str().unwrap().to_string();
    assert_eq!(id, "own_swimming_certificate");
    let k = kind(&v, &id);
    assert_eq!(
        (&k["words"], &k["section_name"]),
        (&json!(["Swim School"]), &json!("Sport"))
    );
    assert_eq!(k["fields"][0]["key"], "name");

    let f = file(
        &st,
        "document",
        "scan 4.pdf",
        "UTOPIA SWIM SCHOOL\nCertificate of achievement\nName: Omar Rivers\nCoach: Bea Lake\nPool code: AB 12345\nValid until: 2 Feb 2031",
    );
    let look = json!({"wait": true});
    ok(&h, "POST /api/papers/look", &[], look.clone());
    let (_, p) = call(&h, "GET /api/papers/{id}", &[("id", &f.to_string())], "");
    assert_eq!(
        (&p["type"], &p["type_name"]),
        (&json!(id), &json!("Swimming certificate")),
        "{p}"
    );
    assert_eq!(p["people"], json!(["Omar Rivers"]));
    let value = |k: &str| {
        p["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["key"] == k)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(value("coach")["value"], "Bea Lake", "{p}");
    assert_eq!(value("expires")["value"], "2031-02-02", "{p}");
    // the number is hidden, as an ID is
    assert_eq!(
        (&value("pool_code")["hidden"], &value("pool_code")["value"]),
        (&json!(true), &Value::Null)
    );
    assert!(!p.to_string().contains("12345"));

    // taken away: the suggestion goes, and it isn't made again
    let (s, v) = away(&h, "DELETE /api/papers/types", &[("id", &id)]);
    assert_eq!((s, &v["documents"]), (200, &json!(0)));
    ok(&h, "POST /api/papers/look", &[], look);
    let (_, p) = call(&h, "GET /api/papers/{id}", &[("id", &f.to_string())], "");
    assert_ne!(p["type"], json!(id));
}

#[test]
fn fusions_own_kinds_can_be_changed_and_taken_away() {
    let h = home("");
    let st = h.api.store().unwrap();
    person(&st, "Omar Rivers");
    let report = "SCHOOL REPORT\nStudent: Omar Rivers\nYear level: 4";
    let f = file(&st, "document", "a.pdf", report).to_string();
    let p = ok(&h, "PUT /api/papers/{id}", &[("id", &f)], json!({}));
    assert_eq!(p["type"], "report_card");
    // its name changes everywhere it's shown
    ok(
        &h,
        "PUT /api/papers/types",
        &[],
        json!({"id": "report_card", "name": "Zeugnis", "words": ["Jahreszeugnis"]}),
    );
    assert_eq!(filed(&h)["items"][0]["type_name"], "Zeugnis");
    let g = file(&st, "document", "b.pdf", "Jahreszeugnis\nName: Omar Rivers").to_string();
    assert_eq!(
        call(&h, "GET /api/papers/{id}", &[("id", &g)], "").1["type"],
        "report_card"
    );
    // a document that is one keeps its name when the kind is taken away; it isn't offered for others
    let (_, v) = away(&h, "DELETE /api/papers/types", &[("id", "report_card")]);
    assert_eq!(v["documents"], 1);
    assert_eq!(filed(&h)["items"][0]["type_name"], "Zeugnis");
    let offered = |id: &str| {
        call(&h, "GET /api/papers/{id}", &[("id", id)], "").1["types"]
            .as_array()
            .unwrap()
            .iter()
            .any(|k| k["id"] == "report_card")
    };
    assert!(offered(&f) && !offered(&g));
    let v = ok(
        &h,
        "PUT /api/papers/types",
        &[],
        json!({"id": "report_card"}),
    );
    assert_eq!(kind(&v, "report_card")["removed"], false);
    for bad in [
        json!({"name": "Passport"}),
        json!({}),
        json!({"id": "nothing", "name": "X"}),
        json!({"name": "X", "words": ["a"]}),
        json!({"name": "X", "fields": [{"label": "A"}, {"label": "a"}]}),
        json!({"name": "X", "fields": [{"label": "A", "kind": "colour"}]}),
        json!({"name": "X", "notice": -4}),
    ] {
        let (s, v) = call(&h, "PUT /api/papers/types", &[], &bad.to_string());
        assert!(s == 400 || s == 404, "{bad}: {v}");
    }
}

#[test]
fn a_catalogue_from_before_keeps_what_it_had() {
    let h = home("");
    let st = h.api.store().unwrap();
    let id = file(&st, "document", "a.pdf", "words");
    crate::schema::ensure(&st).unwrap();
    // as version 1 left it, with a section of the owner's written on a document
    st.with(|db| {
        for t in ["paper_sections", "paper_kinds", "person_date_answers", "person_dates"] {
            db.execute(&format!("DROP TABLE {t}"), &[])?;
        }
        db.execute("UPDATE meta SET value = '1' WHERE key = 'fusion_papers_schema'", &[])?;
        db.execute(
            "INSERT INTO papers(resource_id, state, section, type, by, created, updated) VALUES (?, 'filed', 'Utopia', '', 'you', 1, 1)",
            &[crate::store::i(id)],
        )?;
        db.commit()
    })
    .unwrap();
    // another opening of the same catalogue: this one remembers having the tables
    let again = fusion_reads::api::Api::new(h.api.env.clone(), None, None);
    let st = again.store().unwrap();
    assert!(!crate::schema::here_own(&st).unwrap());
    let own = crate::setup::Setup::read(&st).unwrap();
    assert_eq!(own.section_name("Utopia"), "Utopia");
    crate::schema::ensure(&st).unwrap();
    assert!(crate::schema::here_own(&st).unwrap());
    crate::setup::put_section(&st, Some("Utopia"), Some("Island")).unwrap();
    let p = crate::store::get(&st, id).unwrap().unwrap();
    assert_eq!(
        (&p["section"], &p["section_name"]),
        (&json!("Utopia"), &json!("Island"))
    );
}
