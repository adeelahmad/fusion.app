//! With real servers: `python3 rust/tools/dav_servers.py cargo test --release --manifest-path rust/contacts/Cargo.toml a_real_server`.

use serde_json::json;

use super::{Home, home, run};
use crate::far;
use crate::store::{self, OWN, books};

fn two() -> (Home, Home) {
    (home(), home())
}

fn sync(h: &Home) {
    far::all_now(&h.st(), &h.path()).unwrap();
    for b in books(&h.st()).unwrap() {
        assert_eq!(b.error, None, "{b:?}");
        assert_eq!(b.waiting, 0, "{b:?}");
    }
}

fn connect(h: &Home, said: &[&str]) -> String {
    let ask = serde_json::from_value(
        json!({"kind": "other", "url": said[0], "user": said[1], "password": said[2]}),
    )
    .unwrap();
    let (a, found) =
        fusion_dav::accounts::connect(&h.path(), &ask, fusion_dav::Service::Contacts).unwrap();
    far::arrived(&h.st(), &a.id, &found.collections).unwrap();
    a.id
}

fn add(h: &Home, d: serde_json::Value) -> String {
    store::create(&h.st(), serde_json::from_value(d).unwrap(), None).unwrap()
}

/// Two computers and one server: what's written on one is on the other, whoever changed what.
#[test]
fn a_real_server() {
    let Ok(said) = std::env::var("FUSION_DAV_REAL") else {
        return;
    };
    let said: Vec<&str> = said.split(' ').collect();
    let (a, b) = two();
    // one from before the address book was connected
    add(
        &a,
        json!({"name": "Ines Reed", "fields": [{"kind": "phone", "value": "0400 000 077", "label": "mobile"}]}),
    );
    let account = connect(&a, &said);
    connect(&b, &said);
    let main = books(&a.st())
        .unwrap()
        .into_iter()
        .find(|b| b.main)
        .unwrap();
    assert_ne!(main.id, OWN, "new contacts go to the server");
    assert_eq!(far::only_here(&a.st()).unwrap(), 1);
    assert_eq!(far::change(&a.st(), &main.id, None, None, true).unwrap(), 1);
    let omar = add(
        &a,
        json!({"name": "Omar Rivers", "birthday": "1980-04-03", "note": "Likes tea; and, cake\nand rain",
        "fields": [{"kind": "email", "value": "omar@home.example", "label": "home"}]}),
    );
    sync(&a);
    sync(&b);
    assert_eq!(b.names(), ["Ines Reed", "Omar Rivers"]);
    let there = |h: &Home, name: &str| h.one(name)["ref"].as_str().unwrap().to_string();
    let got = store::get(&b.st(), &there(&b, "Omar Rivers")).unwrap();
    assert_eq!(got["details"]["note"], "Likes tea; and, cake\nand rain");
    assert_eq!(got["details"]["birthday"], "1980-04-03");

    // both change the same one, each something else
    let change = |h: &Home, key: &str, k: &str, v: serde_json::Value| {
        let mut d = store::get(&h.st(), key).unwrap()["details"].clone();
        d[k] = v;
        store::save(&h.st(), key, serde_json::from_value(d).unwrap()).unwrap();
    };
    change(&a, &omar, "company", json!("Tide Co"));
    let theirs = there(&b, "Omar Rivers");
    change(&b, &theirs, "nickname", json!("Oz"));
    sync(&a);
    sync(&b);
    sync(&a);
    for (h, key) in [(&a, &omar), (&b, &theirs)] {
        let d = store::get(&h.st(), key).unwrap()["details"].clone();
        assert_eq!(
            (d["company"].as_str(), d["nickname"].as_str()),
            (Some("Tide Co"), Some("Oz")),
            "{d}"
        );
    }

    // deleted on one, gone on the other; put back, there again
    let cards = store::remove(&b.st(), &[there(&b, "Ines Reed")]).unwrap();
    sync(&b);
    sync(&a);
    assert_eq!(a.names(), ["Omar Rivers"]);
    store::restore(&b.st(), &cards).unwrap();
    sync(&b);
    sync(&a);
    assert_eq!(a.names(), ["Ines Reed", "Omar Rivers"]);

    // turned off: they aren't here, and are there; on again: they're back
    far::change(&a.st(), &main.id, Some(false), None, false).unwrap();
    assert!(a.names().is_empty());
    sync(&a);
    far::change(&a.st(), &main.id, Some(true), Some(true), false).unwrap();
    sync(&a);
    assert_eq!(a.names(), ["Ines Reed", "Omar Rivers"]);

    // disconnected, and kept
    fusion_dav::accounts::forget(&a.path(), &account, fusion_dav::Service::Contacts).unwrap();
    far::left(&a.st(), &account, true).unwrap();
    assert_eq!(a.names(), ["Ines Reed", "Omar Rivers"]);
    assert_eq!(books(&a.st()).unwrap().len(), 1);
    sync(&b);
    assert_eq!(b.names(), ["Ines Reed", "Omar Rivers"]);
}

/// Leaving an address book never loses what it doesn't have yet.
#[test]
fn what_the_server_never_got_stays() {
    let h = home();
    let there = [fusion_dav::Collection {
        url: "https://dav.example/book/".into(),
        name: "Phone".into(),
        writable: true,
        ..fusion_dav::Collection::default()
    }];
    far::arrived(&h.st(), "acc", &there).unwrap();
    let id = books(&h.st())
        .unwrap()
        .into_iter()
        .find(|b| b.main)
        .unwrap()
        .id;
    add(&h, json!({"name": "Sent Already"}));
    add(&h, json!({"name": "Not Yet"}));
    run(
        &h.st(),
        "UPDATE contact_cards SET dirty = 0, href = '/book/a.vcf', etag = '1' WHERE name = 'Sent Already'",
        &[],
    );
    far::change(&h.st(), &id, Some(false), None, false).unwrap();
    assert_eq!(h.names(), ["Not Yet"]);
    assert!(
        books(&h.st())
            .unwrap()
            .iter()
            .any(|b| b.id == OWN && b.main)
    );
    // the server has no such book any more: what was in it stays
    far::change(&h.st(), &id, Some(true), Some(true), false).unwrap();
    add(&h, json!({"name": "Third One"}));
    far::arrived(&h.st(), "acc", &[]).unwrap();
    assert_eq!(h.names(), ["Not Yet", "Third One"]);
}
