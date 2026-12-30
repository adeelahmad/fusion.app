use serde_json::{Value, json};

use super::{home, vcard};

#[test]
fn the_same_file_twice_adds_nothing() {
    let h = home();
    let file = [
        vcard("Omar Rivers", &["TEL:0400000001"]),
        vcard("Sam", &[]),
        vcard("Hina", &["EMAIL:hina@example.com"]),
        vcard("Sam", &["TEL:0400000007"]),
    ]
    .concat();
    let a = h.import(&file);
    assert_eq!(
        (a["added"].clone(), a["filled"].clone(), a["same"].clone()),
        (json!(4), json!(0), json!(0))
    );
    let b = h.import(&file);
    assert_eq!(
        (b["added"].clone(), b["filled"].clone(), b["same"].clone()),
        (json!(0), json!(0), json!(4))
    );
    // more of someone there already is added to them, and what they had stays
    let c = h.import(&vcard(
        "Omar Rivers",
        &[
            "TEL:+61 400 000 001",
            "EMAIL:omar@example.com",
            "TITLE:Doctor",
        ],
    ));
    assert_eq!(
        (c["added"].clone(), c["filled"].clone()),
        (json!(0), json!(1))
    );
    let one = h.one("Omar Rivers");
    assert_eq!(
        (
            one["phone"].as_str(),
            one["email"].as_str(),
            one["job"].as_str()
        ),
        (Some("0400000001"), Some("omar@example.com"), Some("Doctor"))
    );
    // taken back, one import at a time
    h.yes(
        "POST /api/contacts/import/undo",
        "",
        json!({"batch": c["batch"]}),
    );
    assert_eq!(h.one("Omar Rivers")["email"], Value::Null);
    h.yes(
        "POST /api/contacts/import/undo",
        "",
        json!({"batch": a["batch"]}),
    );
    assert!(h.list().is_empty());
    let d = h.import(&file);
    assert_eq!(d["added"], 4);
}

#[test]
fn google_and_outlook_tables() {
    let h = home();
    let google = "First Name,Middle Name,Last Name,Organization Name,Organization Title,Birthday,Notes,Photo,Labels,E-mail 1 - Label,E-mail 1 - Value,E-mail 2 - Label,E-mail 2 - Value,Phone 1 - Label,Phone 1 - Value,Address 1 - Label,Address 1 - Formatted,Address 1 - Street,Address 1 - City,Address 1 - Postal Code,Relation 1 - Label,Relation 1 - Value,Website 1 - Label,Website 1 - Value\n\
        Omar,J.,Rivers,Tide Co,Doctor, --04-03,\"Two\nlines\",,Friends ::: * myContacts,* Home,omar@example.com,Boat,omar@boat.example,Mobile,+61 400 000 001 ::: +61 400 000 002,Home,\"1 Pier Rd\nNewport\",1 Pier Rd,Newport,3015,Spouse,Lena,Blog,https://omar.example\n\
        ,,,Moss Ltd,,,,,* myContacts,,desk@moss.example,,,,,,,,,,,,,\n,,,,,,,,,,,,,,,,,,,,,,,\n";
    let v = h.import(google);
    assert_eq!(
        (v["added"].clone(), v["failed"].clone()),
        (json!(2), json!(0))
    );
    let o = h.one("Omar J. Rivers");
    let d = &o["details"];
    assert_eq!(
        (
            d["birthday"].as_str(),
            d["note"].as_str(),
            d["labels"].clone()
        ),
        (Some("--04-03"), Some("Two\nlines"), json!(["Friends"]))
    );
    let f = |v: &str| {
        d["fields"]
            .as_array()
            .unwrap()
            .iter()
            .find(|f| f["value"] == v)
            .unwrap_or_else(|| panic!("no {v} in {d}"))["label"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        (
            f("omar@example.com"),
            f("omar@boat.example"),
            f("+61 400 000 002"),
            f("Lena")
        ),
        (
            "home".into(),
            "Boat".into(),
            "mobile".into(),
            "Spouse".into()
        )
    );
    assert_eq!(f("1 Pier Rd, Newport, 3015"), "home");
    assert_eq!(h.one("Moss Ltd")["person"], Value::Null);

    let outlook = "First Name,Last Name,Title,E-mail Address,Home Phone,Business Phone,Mobile Phone,Job Title,Company,Business Street,Business City,Business Country/Region,Birthday,Categories\r\n\
        Lena,Moss,Ms,lena@example.com,0300000001,0300000002,0400000003,Baker,Moss Ltd,2 Pier Rd,Newport,Australia,20/6/1988,Family;Work\r\n\
        Zed,Reed,,,,,,,,,,,3/4/1990,\r\n";
    assert_eq!(h.import(outlook)["added"], 2);
    let o = h.one("Ms Lena Moss");
    assert_eq!(
        (
            o["details"]["prefix"].as_str(),
            o["job"].as_str(),
            o["details"]["birthday"].as_str()
        ),
        (Some("Ms"), Some("Baker"), Some("1988-06-20"))
    );
    // 3/4 is the 3rd of April or the 4th of March: said in the note, not guessed
    let z = h.one("Zed Reed");
    assert_eq!(
        (
            z["details"]["birthday"].as_str(),
            z["details"]["note"].as_str()
        ),
        (Some(""), Some("Birthday: 3/4/1990"))
    );
    // a plain table, cut by semicolons
    assert_eq!(
        h.import("Name;Email;Phone\nAda Reed;ada@example.com;0400000009\n")["added"],
        1
    );
    let (s, v) = h.raw("POST /api/contacts/import", "", &[], b"a,b\n1,2\n".to_vec());
    assert_eq!(s, 400);
    assert!(v["error"].as_str().unwrap().contains("first row"), "{v}");
    assert_eq!(
        h.raw(
            "POST /api/contacts/import",
            "",
            &[],
            b"PK\x03\x04zip".to_vec()
        )
        .0,
        400
    );
}

#[test]
fn out_and_in_again() {
    let h = home();
    h.import(
        &[
            vcard(
                "Omar Rivers",
                &["TEL:0400000001", "X-ODD;A=b:kept", "UID:a"],
            ),
            vcard(
                "Lena Rivers",
                &["EMAIL:lena@example.com", "CATEGORIES:Family", "UID:b"],
            ),
        ]
        .concat(),
    );
    let r = h.reply("GET /api/contacts/export", "", &[], Vec::new());
    let text = String::from_utf8(r.bytes()).unwrap();
    assert_eq!(text.matches("BEGIN:VCARD").count(), 2);
    assert!(text.contains("X-ODD;A=b:kept"));
    let one = h.reply(
        "GET /api/contacts/export",
        "",
        &[("label", "Family")],
        Vec::new(),
    );
    assert!(
        one.headers()
            .iter()
            .any(|(_, v)| v.contains("Lena Rivers.vcf")),
        "{:?}",
        one.headers()
    );
    let other = home();
    assert_eq!(other.import(&text)["added"], 2);
    assert_eq!(other.names(), h.names());
}

#[test]
fn a_whole_phones_worth() {
    let h = home();
    let file: String = (0..3000)
        .map(|n| {
            vcard(
                &format!("Person{n} Family{}", n % 700),
                &[
                    &format!("TEL:04{n:08}"),
                    &format!("EMAIL:p{n}@example.com"),
                    &format!("UID:u{n}"),
                ],
            )
        })
        .collect();
    let t = std::time::Instant::now();
    assert_eq!(h.import(&file)["added"], 3000);
    let took = t.elapsed();
    let t = std::time::Instant::now();
    assert_eq!(h.yes("GET /api/contacts", "", Value::Null)["total"], 3000);
    println!(
        "3,000 contacts read in {took:?}, listed in {:?}",
        t.elapsed()
    );
    assert!(took.as_secs() < 60);
}

/// An AI has no file of its own to send: it names one on this computer, or gives the words.
#[test]
fn a_file_named_instead_of_sent() {
    let h = home();
    let vcf = "BEGIN:VCARD\r\nVERSION:3.0\r\nFN:Named File\r\nTEL:0400 000 071\r\nEND:VCARD\r\n";
    let at = h.path().join("some.vcf");
    std::fs::write(&at, vcf).unwrap();
    let import = |b: Value| h.ask("POST /api/contacts/import", "", &[], b);
    let (code, v) = import(json!({"path": at.to_string_lossy(), "label": "Club"}));
    assert_eq!((code, &v["added"]), (200, &json!(1)), "{v}");
    let find = |l: &str| {
        h.ask("GET /api/contacts", "", &[("label", l)], Value::Null)
            .1
    };
    assert_eq!(find("Club")["items"][0]["name"], "Named File");
    let (code, _) = h.ask(
        "POST /api/contacts/import/undo",
        "",
        &[],
        json!({"batch": v["batch"]}),
    );
    assert_eq!((code, &find("Club")["found"]), (200, &json!(0)));
    let (code, v) = import(json!({"text": vcf.replace("Named File", "Given Words")}));
    assert_eq!((code, &v["added"]), (200, &json!(1)), "{v}");

    for bad in [
        json!({"path": "some.vcf"}),
        json!({"path": h.path().join("none.vcf").to_string_lossy()}),
        json!({"path": h.path().to_string_lossy()}),
        json!({"label": "Club"}),
    ] {
        let (code, v) = import(bad.clone());
        assert!((400..500).contains(&code), "{bad}: {code} {v}");
    }

    let all = h
        .ask("GET /api/contacts", "", &[("q", "Given")], Value::Null)
        .1;
    let key = all["items"][0]["ref"].as_str().unwrap().to_string();
    let png = h.path().join("face.png");
    std::fs::write(&png, b"\x89PNG\r\n\x1a\n invented").unwrap();
    let (code, v) = h.ask(
        "PUT /api/contacts/{id}/photo",
        &key,
        &[],
        json!({"path": png.to_string_lossy()}),
    );
    assert_eq!(code, 200, "{v}");
    assert!(v["photo"].is_string(), "{v}");
}
