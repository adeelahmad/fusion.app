use serde_json::{Value, json};

use super::{email, home, person, run, vcard};

#[test]
fn a_contact_is_the_person_fusion_knows() {
    let h = home();
    let st = h.st();
    // (Hina speaks in the fixture's recordings)
    let v = h.yes("POST /api/contacts", "", json!({"name": "Hina", "fields": [email("hina@example.com", "home")], "birthday": "3 April 1990"}));
    assert_eq!(v["person"], "Hina");
    let voices = |n: &str| {
        fusion_papers::store::all(
            &st,
            "SELECT id FROM voices WHERE name = ?",
            &[pycompat::Py::Str(n.into())],
        )
        .unwrap()
        .len()
    };
    assert_eq!(voices("Hina"), 1);
    assert_eq!(h.birthday("Hina").as_deref(), Some("1990-04-03"));
    // someone new becomes a person; a company doesn't
    let v = h.yes("POST /api/contacts", "", json!({"name": "Omar Rivers", "company": "Tide Co", "fields": [{"kind": "phone", "value": "0400 000 001", "label": "mobile"}]}));
    assert_eq!(
        (v["person"].as_str(), v["phone"].as_str()),
        (Some("Omar Rivers"), Some("0400 000 001"))
    );
    let v = h.yes(
        "POST /api/contacts",
        "",
        json!({"company": "Tide Co", "business": true, "fields": [email("desk@tide.example", "")]}),
    );
    assert_eq!(
        (
            v["person"].clone(),
            v["business"].clone(),
            voices("Tide Co")
        ),
        (Value::Null, json!(true), 0)
    );
    // two of one name are two people, until the owner says otherwise
    let v = h.yes(
        "POST /api/contacts",
        "",
        json!({"name": "Omar Rivers", "company": "Moss Ltd"}),
    );
    assert_eq!(v["person"], "Omar Rivers (Moss Ltd)");
    assert_eq!(
        h.names(),
        ["Hina", "Omar Rivers", "Omar Rivers (Moss Ltd)", "Tide Co"]
    );
    let find = |q: &str| {
        h.ask("GET /api/contacts", "", &[("q", q)], Value::Null).1["items"]
            .as_array()
            .unwrap()
            .iter()
            .map(|v| v["name"].as_str().unwrap().to_string())
            .collect::<Vec<_>>()
    };
    assert_eq!(find("+61 400 000 001"), ["Omar Rivers"]);
    assert_eq!(find("tide desk"), ["Tide Co"]);
    assert_eq!(find("moss"), ["Omar Rivers (Moss Ltd)"]);
    assert!(find("nobody").is_empty());
}

#[test]
fn a_change_goes_both_ways() {
    let h = home();
    let st = h.st();
    let v = h.yes(
        "POST /api/contacts",
        "",
        json!({"name": "Omar Rivers", "birthday": "3 April"}),
    );
    let key = v["ref"].as_str().unwrap().to_string();
    // renamed on the contact: the person is
    let mut d = v["details"].clone();
    d["name"] = json!("Omar Reed");
    d["given"] = json!("");
    d["family"] = json!("");
    let v = h.yes("PUT /api/contacts/{id}", &key, d);
    assert_eq!(
        (v["person"].as_str(), v["details"]["family"].as_str()),
        (Some("Omar Reed"), Some("Reed"))
    );
    // renamed in People, and a birthday changed there: the card follows
    st.rename_voice("Omar Reed", "Omar Moss").unwrap();
    fusion_papers::days::save(
        &st,
        None,
        &fusion_papers::days::Put {
            person: Some("Omar Moss".into()),
            date: Some("1990-04-03".into()),
            ..Default::default()
        },
    )
    .unwrap();
    assert_eq!(crate::settle::every(&st).unwrap(), 1);
    assert_eq!(crate::settle::every(&st).unwrap(), 0);
    let v = h.one("Omar Moss");
    assert_eq!(
        (
            v["details"]["name"].as_str(),
            v["details"]["family"].as_str(),
            v["details"]["birthday"].as_str()
        ),
        (Some("Omar Moss"), Some("Moss"), Some("1990-04-03"))
    );
    // a birthday taken off the card is taken off the person
    let mut d = v["details"].clone();
    d["birthday"] = json!("");
    h.yes("PUT /api/contacts/{id}", &key, d);
    assert_eq!(h.birthday("Omar Moss"), None);
    // a name someone else has isn't taken silently
    let mut d = h.one("Omar Moss")["details"].clone();
    d["name"] = json!("Hina");
    let (s, v) = h.ask("PUT /api/contacts/{id}", &key, &[], d);
    assert_eq!(s, 400);
    assert!(
        v["error"]
            .as_str()
            .unwrap()
            .contains("already a person called Hina"),
        "{v}"
    );
}

#[test]
fn deleted_and_put_back() {
    let h = home();
    let st = h.st();
    h.import(
        &[
            vcard(
                "Omar Rivers",
                &["BDAY:1990-04-03", "TEL:0400000001", "UID:a"],
            ),
            vcard("Hina", &["TEL:0400000002", "UID:b"]),
        ]
        .concat(),
    );
    let refs: Vec<Value> = h.list().iter().map(|v| v["ref"].clone()).collect();
    let v = h.yes("POST /api/contacts/delete", "", json!({"refs": refs}));
    assert!(h.list().is_empty());
    // the person made for the contact goes with it, the one who speaks in recordings stays
    let there = |n: &str| {
        !fusion_papers::store::all(
            &st,
            "SELECT id FROM voices WHERE name = ?",
            &[pycompat::Py::Str(n.into())],
        )
        .unwrap()
        .is_empty()
    };
    assert_eq!((there("Omar Rivers"), there("Hina")), (false, true));
    assert_eq!(
        h.yes("GET /api/contacts/deleted", "", Value::Null)["items"]
            .as_array()
            .unwrap()
            .len(),
        2
    );
    h.yes(
        "POST /api/contacts/restore",
        "",
        json!({"cards": v["cards"]}),
    );
    assert_eq!(h.names(), ["Hina", "Omar Rivers"]);
    assert_eq!(h.birthday("Omar Rivers").as_deref(), Some("1990-04-03"));
    // someone with a file about them stays someone, whatever happens to their contact
    run(&st, "UPDATE person_dates SET note = 'cake'", &[]);
    let k = h.one("Omar Rivers")["ref"].clone();
    h.yes("POST /api/contacts/delete", "", json!({"refs": [k]}));
    assert!(there("Omar Rivers"));
    // after a month they're forgotten
    run(
        &st,
        "UPDATE contact_cards SET gone = gone - 40 * 86400 WHERE gone IS NOT NULL",
        &[],
    );
    crate::store::purge(&st).unwrap();
    assert!(
        h.yes("GET /api/contacts/deleted", "", Value::Null)["items"]
            .as_array()
            .unwrap()
            .is_empty()
    );
}

#[test]
fn doubles_are_joined_and_parted() {
    let h = home();
    h.import(
        &[
            vcard("Omar Rivers", &["EMAIL:omar@example.com", "UID:a"]),
            vcard(
                "Dad",
                &["EMAIL:omar@example.com", "TEL:0400000001", "UID:b"],
            ),
            vcard("Lena Rivers", &["TEL:0300000009", "UID:c"]),
            vcard("Zed Rivers", &["TEL:0300000009", "UID:d"]),
            vcard("Sam", &["UID:e"]),
            vcard("Sam", &["TEL:0400000007", "UID:f"]),
        ]
        .concat(),
    );
    // one address is one person's; a home's number is a family's, and two Sams are two people
    let same = h.yes("GET /api/contacts/same", "", Value::Null);
    let items = same["items"].as_array().unwrap();
    assert_eq!(items.len(), 1, "{same}");
    assert_eq!(
        (
            items[0]["a"]["name"].as_str(),
            items[0]["b"]["name"].as_str()
        ),
        (Some("Omar Rivers"), Some("Dad"))
    );
    let v = h.yes(
        "POST /api/contacts/join",
        "",
        json!({"into": items[0]["a"]["ref"], "other": items[0]["b"]["ref"]}),
    );
    let one = h.one("Omar Rivers");
    assert_eq!(
        (
            one["cards"].as_array().unwrap().len(),
            one["phone"].as_str()
        ),
        (2, Some("0400000001"))
    );
    assert_eq!(
        one["details"]["fields"]
            .as_array()
            .unwrap()
            .iter()
            .filter(|f| f["kind"] == "email")
            .count(),
        1
    );
    assert_eq!(h.names().len(), 5);
    // undone as People undoes it
    let id = v["merges"][0]["id"].to_string();
    let (s, r) = h.ask("POST /api/merges/{id}/undo", &id, &[], json!({}));
    assert_eq!(s, 200, "{r}");
    assert_eq!(h.names().len(), 6);
    // said to be two: not asked again
    h.yes(
        "POST /api/contacts/apart",
        "",
        json!({"cards": items[0]["cards"]}),
    );
    assert_eq!(h.yes("GET /api/contacts/same", "", Value::Null)["total"], 0);
}

#[test]
fn a_card_that_isnt_theirs_gets_its_own_person() {
    let h = home();
    let st = h.st();
    let v = h.yes("POST /api/contacts", "", json!({"name": "Hina", "birthday": "1990-04-03", "fields": [email("other@example.com", "")]}));
    let hina = person(&st, "Hina");
    let v = h.yes(
        "POST /api/contacts/apart",
        "",
        json!({"card": v["cards"][0]["id"]}),
    );
    assert_eq!(v["person"], "Hina 2");
    assert_eq!(
        (h.birthday("Hina"), h.birthday("Hina 2").as_deref()),
        (None, Some("1990-04-03"))
    );
    assert_eq!(person(&st, "Hina"), hina);
    // and its name on the card is still Hina
    assert_eq!(v["details"]["name"], "Hina");
    crate::settle::every(&st).unwrap();
    assert_eq!(h.one("Hina 2")["details"]["name"], "Hina");
}

#[test]
fn labels_and_photos() {
    let h = home();
    h.import(&[vcard("Omar Rivers", &["CATEGORIES:Friends", "UID:a"]), vcard("Lena Rivers", &["UID:b"]),
        "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Rowing\r\nN:Rowing\r\nX-ADDRESSBOOKSERVER-KIND:group\r\nX-ADDRESSBOOKSERVER-MEMBER:urn:uuid:b\r\nUID:g\r\nEND:VCARD\r\n".into()].concat());
    // an Apple group is a label, not a contact
    assert_eq!(h.names(), ["Lena Rivers", "Omar Rivers"]);
    assert_eq!(h.one("Lena Rivers")["labels"], json!(["Rowing"]));
    let refs: Vec<Value> = h.list().iter().map(|v| v["ref"].clone()).collect();
    h.yes(
        "POST /api/contacts/label",
        "",
        json!({"refs": refs, "add": ["Family"], "drop": ["Friends"]}),
    );
    assert_eq!(h.one("Omar Rivers")["labels"], json!(["Family"]));
    let l = h
        .ask("GET /api/contacts", "", &[("label", "Rowing")], Value::Null)
        .1;
    assert_eq!(
        (l["found"].clone(), l["total"].clone()),
        (json!(1), json!(2))
    );
    let k = refs[1].as_str().unwrap();
    let png = b"\x89PNG\r\n\x1a\nrest".to_vec();
    let (s, v) = h.raw("PUT /api/contacts/{id}/photo", k, &[], png.clone());
    assert_eq!(s, 200, "{v}");
    let photo = v["photo"].as_str().unwrap();
    let id = photo
        .trim_start_matches("/api/contacts/photo/")
        .split('?')
        .next()
        .unwrap();
    let r = h.reply("GET /api/contacts/photo/{card}", id, &[], Vec::new());
    assert_eq!((r.content_type().as_str(), r.bytes()), ("image/png", png));
    assert_eq!(
        h.raw(
            "PUT /api/contacts/{id}/photo",
            k,
            &[],
            b"<svg onload=x>".to_vec()
        )
        .0,
        400
    );
    h.yes("DELETE /api/contacts/{id}/photo", k, Value::Null);
    assert_eq!(h.one("Omar Rivers")["photo"], Value::Null);
}

#[test]
fn nothing_there_makes_nothing() {
    let h = home();
    let v = h.yes("GET /api/contacts", "", Value::Null);
    assert_eq!(
        (v["total"].clone(), v["books"].clone()),
        (json!(0), json!([]))
    );
    assert_eq!(h.yes("GET /api/contacts/same", "", Value::Null)["total"], 0);
    assert!(!crate::schema::here(&h.st()).unwrap());
    assert_eq!(
        h.ask("GET /api/contacts/{id}", "v99999", &[], Value::Null)
            .0,
        404
    );
}

#[test]
fn someone_known_gets_a_way_to_reach_them() {
    let h = home();
    let v = crate::tests::person(&h.st(), "Ines Moss");
    let k = format!("v{v}");
    let c = h.yes("GET /api/contacts/{id}", &k, Value::Null);
    assert_eq!(
        (
            c["name"].as_str(),
            c["cards"].clone(),
            c["details"]["family"].as_str()
        ),
        (Some("Ines Moss"), json!([]), Some("Moss"))
    );
    assert!(h.names().is_empty());
    let mut d = c["details"].clone();
    d["fields"] = json!([email("ines@example.com", "home")]);
    let c = h.yes("PUT /api/contacts/{id}", &k, d);
    assert_eq!(
        (c["ref"].as_str(), c["email"].as_str(), c["person"].as_str()),
        (
            Some(k.as_str()),
            Some("ines@example.com"),
            Some("Ines Moss")
        )
    );
    // deleting the contact leaves the person as they were
    h.yes("POST /api/contacts/delete", "", json!({"refs": [k]}));
    assert!(h.names().is_empty());
    assert_eq!(
        crate::store::person(&h.st(), v).unwrap().as_deref(),
        Some("Ines Moss")
    );
    assert_eq!(
        h.ask("GET /api/contacts/{id}", "v999999", &[], Value::Null)
            .0,
        404
    );
}

#[test]
fn a_change_says_only_what_changes() {
    let h = home();
    let c = h.yes("POST /api/contacts", "", json!({"name": "Omar J. Rivers", "note": "Tea", "fields": [email("omar@example.com", "home")]}));
    let k = c["ref"].as_str().unwrap().to_string();
    let c = h.yes("PUT /api/contacts/{id}", &k, json!({"job": "Pilot", "add": [{"kind": "phone", "label": "mobile", "value": "0400 000 001"}]}));
    assert_eq!(
        (
            c["name"].as_str(),
            c["job"].as_str(),
            c["email"].as_str(),
            c["phone"].as_str(),
            c["details"]["note"].as_str()
        ),
        (
            Some("Omar J. Rivers"),
            Some("Pilot"),
            Some("omar@example.com"),
            Some("0400 000 001"),
            Some("Tea")
        )
    );
    let c = h.yes("PUT /api/contacts/{id}", &k, json!({"name": "Omar Moss"}));
    assert_eq!(
        (
            c["name"].as_str(),
            c["person"].as_str(),
            c["details"]["given"].as_str(),
            c["details"]["family"].as_str()
        ),
        (
            Some("Omar Moss"),
            Some("Omar Moss"),
            Some("Omar"),
            Some("Moss")
        )
    );
    let c = h.yes(
        "PUT /api/contacts/{id}",
        &k,
        json!({"family": "Reed", "fields": []}),
    );
    assert_eq!(
        (c["name"].as_str(), c["email"].clone()),
        (Some("Omar Reed"), Value::Null)
    );
}

/// Deleted and put back straight after a join was undone, or once the owner said they're two: each keeps their own person.
#[test]
fn put_back_as_who_they_were() {
    for said in [false, true] {
        let h = home();
        h.import(
            &[
                vcard("Lena Moss", &["EMAIL:lena@moss.example", "UID:a"]),
                vcard("Len Moss", &["EMAIL:lena@moss.example", "UID:b"]),
            ]
            .concat(),
        );
        let pair = h.yes("GET /api/contacts/same", "", Value::Null)["items"][0].clone();
        let v = h.yes(
            "POST /api/contacts/join",
            "",
            json!({"into": pair["a"]["ref"], "other": pair["b"]["ref"]}),
        );
        let id = v["merges"][0]["id"].to_string();
        assert_eq!(
            h.ask("POST /api/merges/{id}/undo", &id, &[], json!({})).0,
            200
        );
        if said {
            h.yes(
                "POST /api/contacts/apart",
                "",
                json!({"cards": pair["cards"]}),
            );
        }
        let gone = h.yes(
            "POST /api/contacts/delete",
            "",
            json!({"refs": [h.one("Lena Moss")["ref"]]}),
        );
        h.yes(
            "POST /api/contacts/restore",
            "",
            json!({"cards": gone["cards"]}),
        );
        assert_eq!(h.names(), ["Len Moss", "Lena Moss"], "said: {said}");
    }
}
