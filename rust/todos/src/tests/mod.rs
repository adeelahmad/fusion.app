//! Invented people only, in a copy of the fixture's catalogue.

use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU32, Ordering};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::{Value, json};
use yrs::updates::decoder::Decode;
use yrs::{
    Any, ArrayPrelim, Doc, Map, MapPrelim, ReadTxn, StateVector, Text, TextPrelim, Transact, Update,
};

use crate::page;

struct Home {
    dir: PathBuf,
    api: Arc<Api>,
}

impl Drop for Home {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.dir);
    }
}

static N: AtomicU32 = AtomicU32::new(0);
static SET_UP: Once = Once::new();

fn home() -> Home {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        fusion_catchup::register();
        crate::register();
    });
    let dir = std::env::temp_dir().join(format!(
        "fusion-todos-{}-{}",
        std::process::id(),
        N.fetch_add(1, Ordering::SeqCst)
    ));
    let home = dir.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    std::fs::copy(fx.join("pytts.db"), home.join("pytts.db")).unwrap();
    let mut cfg = std::fs::read_to_string(fx.join("config.yml")).unwrap();
    cfg.push_str("\ngraph_owner_names: [Alex]\n");
    std::fs::write(home.join("config.yml"), cfg).unwrap();
    let mut env = fusion_config::Env::default();
    env.set("HOME", &dir.to_string_lossy());
    env.set("PYTTS_HOME", &home.to_string_lossy());
    env.set("PYTTS_CACHE", &dir.join("cache").to_string_lossy());
    env.set("PYTTS_PYTHON", "/nonexistent/python");
    Home {
        dir,
        api: Arc::new(Api::new(env, None, None)),
    }
}

fn s(v: &str) -> Py {
    Py::Str(v.into())
}

fn n(v: i64) -> Py {
    Py::Int(v.into())
}

fn run(st: &Store, sql: &str, args: &[Py]) {
    st.with(|db| {
        db.execute(sql, args)?;
        db.commit()
    })
    .unwrap();
}

fn call(h: &Home, route: &str, params: &[(&str, &str)], body: &Value) -> (u16, Value) {
    let req = Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: body.to_string().into_bytes(),
        ..Request::default()
    };
    let reply = fusion_reads::api::handle(&h.api, route, &req)
        .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""));
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn all(h: &Home) -> Value {
    let (code, v) = call(h, "GET /api/todos/all", &[], &json!({}));
    assert_eq!(code, 200, "{v}");
    v
}

fn say(h: &Home, which: &Value, what: &Value) -> u16 {
    let which = which.as_str().unwrap();
    call(h, "PATCH /api/todos/found/{ref}", &[("ref", which)], what).0
}

fn texts(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .filter_map(|x| x["text"].as_str())
        .collect()
}

fn find<'a>(v: &'a Value, text: &str) -> &'a Value {
    v.as_array()
        .unwrap()
        .iter()
        .find(|x| x["text"] == text)
        .unwrap_or_else(|| panic!("no {text:?} in {v}"))
}

/// The day so many days from now, by this computer's clock.
fn day(st: &Store, off: i64) -> String {
    fusion_catchup::when::Day(fusion_catchup::store::today(st).unwrap().0 + off).text()
}

/// A page as the editor keeps it: a title, then a note with these lists (id, type, ticked, words).
fn notes(lists: &[(&str, &str, bool, &str)]) -> Vec<u8> {
    let doc = Doc::new();
    let blocks = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    let mut block = |id: &str, flavour: &str, kids: &[&str]| {
        let b = blocks.insert(
            &mut txn,
            id,
            MapPrelim::from([
                ("sys:flavour", Any::from(flavour)),
                ("sys:id", Any::from(id)),
            ]),
        );
        let kids: Vec<Any> = kids.iter().map(|k| Any::from(*k)).collect();
        b.insert(&mut txn, "sys:children", ArrayPrelim::from(kids));
        b
    };
    let ids: Vec<&str> = lists.iter().map(|l| l.0).collect();
    block("root", "affine:page", &["note"]);
    block("note", "affine:note", &ids);
    let made: Vec<_> = ids.iter().map(|id| block(id, "affine:list", &[])).collect();
    for (b, (_, kind, done, words)) in made.iter().zip(lists) {
        b.insert(&mut txn, "prop:type", *kind);
        b.insert(&mut txn, "prop:checked", *done);
        b.insert(&mut txn, "prop:text", TextPrelim::new(*words));
    }
    txn.encode_state_as_update_v1(&StateVector::default())
}

fn keep_notes(st: &Store, target: &str, title: &str, state: Vec<u8>) {
    run(
        st,
        "INSERT INTO pages(target, doc_id, title, state, created, updated) VALUES (?, ?, ?, ?, unixepoch(), unixepoch())",
        &[s(target), s(target), s(title), Py::Bytes(state)],
    );
}

fn person(st: &Store, name: &str) {
    run(
        st,
        "INSERT INTO voices(name, auto) VALUES (?, 0)",
        &[s(name)],
    );
}

/// An email with its people (role, address, name, whose it is).
fn email(st: &Store, id: i64, off: i64, people: &[(&str, &str, Option<&str>)], body: &str) {
    run(
        st,
        "INSERT INTO resources(id, uid, kind, path, name, title, dated, first_seen, updated) VALUES \
         (?, ?, 'email', ?, ?, 'About the weekend', unixepoch(? || ' 12:00', 'utc'), unixepoch(), unixepoch())",
        &[
            n(id),
            s(&format!("{id:016}")),
            s(&format!("/invented/{id}.eml")),
            s(&format!("{id}.eml")),
            s(&day(st, off)),
        ],
    );
    run(
        st,
        "INSERT INTO resource_text(resource_id, kind, text) VALUES (?, 'body', ?)",
        &[n(id), s(body)],
    );
    for (role, address, who) in people {
        run(
            st,
            "INSERT OR IGNORE INTO mail_addresses(address, name, voice_id, how) VALUES (?, NULL, (SELECT id FROM voices WHERE name = ?), 'named')",
            &[s(address), s(who.unwrap_or_default())],
        );
        run(
            st,
            "INSERT INTO mail_people(resource_id, address, role) VALUES (?, ?, ?)",
            &[n(id), s(address), s(role)],
        );
    }
}

#[test]
fn a_pages_checkboxes() {
    let state = notes(&[
        ("a", "todo", false, "Call the  plumber"),
        ("b", "bulleted", false, "Not a box"),
        ("c", "todo", true, "Buy paint"),
        ("d", "todo", false, "  "),
    ]);
    let checks = page::checks(&state).unwrap();
    let got: Vec<_> = checks
        .iter()
        .map(|c| (c.block.as_str(), c.text.as_str(), c.done))
        .collect();
    assert_eq!(
        got,
        [("a", "Call the plumber", false), ("c", "Buy paint", true)]
    );

    // ticked, and nothing else changes; what isn't a box can't be
    let new = page::ticked(&state, "a", true).unwrap().unwrap();
    assert!(page::checks(&new).unwrap()[0].done);
    assert!(page::ticked(&state, "b", true).unwrap().is_none());
    assert!(page::ticked(&state, "z", true).unwrap().is_none());
    assert!(page::checks(b"not a page").is_err());

    // an open page with words typed since takes the tick in and keeps the words
    let open = Doc::new();
    open.transact_mut()
        .apply_update(Update::decode_v1(&state).unwrap())
        .unwrap();
    let blocks = open.get_or_insert_map("blocks");
    {
        let mut txn = open.transact_mut();
        let Some(yrs::Out::YMap(b)) = blocks.get(&txn, "a") else {
            panic!("no block")
        };
        let Some(yrs::Out::YText(t)) = b.get(&txn, "prop:text") else {
            panic!("no text")
        };
        t.insert(&mut txn, 0, "Today: ");
        txn.apply_update(Update::decode_v1(&new).unwrap()).unwrap();
    }
    let both = open
        .transact()
        .encode_state_as_update_v1(&StateVector::default());
    let c = &page::checks(&both).unwrap()[0];
    assert_eq!((c.text.as_str(), c.done), ("Today: Call the plumber", true));
}

#[test]
fn the_list_and_notes_together() {
    let h = home();
    let st = h.api.store().unwrap();
    let (code, made) = call(
        &h,
        "POST /api/todos",
        &[],
        &json!({"text": "Renew the library card", "due": day(&st, 2)}),
    );
    assert_eq!(code, 200, "{made}");
    keep_notes(
        &st,
        "garden",
        "Garden",
        notes(&[
            ("a", "todo", false, "Order seeds"),
            ("b", "todo", true, "Mow"),
        ]),
    );
    // notes of a recording that's gone aren't on the list
    keep_notes(
        &st,
        "m999999",
        "Gone",
        notes(&[("a", "todo", false, "Lost")]),
    );

    let v = all(&h);
    assert_eq!(
        texts(&v["todos"]),
        ["Renew the library card", "Order seeds"]
    );
    assert_eq!(v["open"], 2);
    let seeds = find(&v["todos"], "Order seeds").clone();
    assert_eq!(seeds["source"]["title"], "Garden");
    assert_eq!(seeds["source"]["href"], "/notes/garden");

    // ticked here, ticked in the page; and back
    assert_eq!(say(&h, &seeds["ref"], &json!({"done": true})), 200);
    assert_eq!(texts(&all(&h)["todos"]), ["Renew the library card"]);
    let ticked = crate::page::all(&st).unwrap();
    assert!(
        ticked
            .iter()
            .any(|p| p.target == "garden" && p.checks[0].done)
    );
    assert_eq!(say(&h, &seeds["ref"], &json!({"done": false})), 200);
    assert_eq!(all(&h)["open"], 2);

    // the list's own line, the same
    let card = find(&v["todos"], "Renew the library card")["ref"].clone();
    assert_eq!(say(&h, &card, &json!({"done": true})), 200);
    let (_, mine) = call(&h, "GET /api/todos", &[], &json!({}));
    assert_eq!(mine["todos"], json!([]));

    // what it can't do, it says
    assert_eq!(say(&h, &seeds["ref"], &json!({"no": true})), 400);
    assert_eq!(
        say(&h, &seeds["ref"], &json!({"done": true, "no": true})),
        400
    );
    for gone in [
        "notes:garden:z",
        "talk:9",
        "email:9",
        "list:none",
        "else:1",
        "x",
    ] {
        assert_eq!(say(&h, &json!(gone), &json!({"done": true})), 404, "{gone}");
    }
}

#[test]
fn promises_in_calls_are_suggested_first() {
    let h = home();
    let st = h.api.store().unwrap();
    person(&st, "Alex");
    person(&st, "Maya");
    let today = day(&st, 0);
    run(
        &st,
        "INSERT INTO media(id, path, name, title, duration, dated) VALUES (900, '/invented/c.wav', 'c.wav', 'Call with Maya', 60, unixepoch(? || ' 00:30', 'utc'))",
        &[s(&today)],
    );
    for (k, (who, text)) in [
        ("Alex", "I'll send you the photos from the picnic tomorrow."),
        ("Maya", "Thanks. I'll bring your ladder back on Saturday."),
    ]
    .iter()
    .enumerate()
    {
        run(
            &st,
            "INSERT INTO speakers(media_id, label, voice_id) VALUES (900, ?, (SELECT id FROM voices WHERE name = ?))",
            &[s(who), s(who)],
        );
        run(
            &st,
            "INSERT INTO segments(media_id, idx, t0, t1, speaker, text) VALUES (900, ?, ?, ?, ?, ?)",
            &[
                n(k as i64),
                Py::Float(k as f64 * 5.0),
                Py::Float(k as f64 * 5.0 + 4.0),
                s(who),
                s(text),
            ],
        );
    }
    fusion_catchup::read::catch_up(&st, &|_, _| true).unwrap();

    // only the owner's own promise, and as a suggestion
    let v = all(&h);
    assert_eq!(v["me_known"], true);
    assert_eq!(v["todos"], json!([]));
    assert_eq!(v["suggested"].as_array().unwrap().len(), 1, "{v}");
    let p = v["suggested"][0].clone();
    assert_eq!(p["person"], "Maya");
    assert_eq!(p["due"], day(&st, 1));
    assert_eq!(p["source"]["href"], "/file/900?t=0");

    let count = |v: &Value| (v["open"].clone(), v["suggested"].as_array().unwrap().len());
    // kept, taken back, kept, done, not done
    for (what, want) in [
        (json!({"keep": true}), (json!(1), 0)),
        (json!({"keep": false}), (json!(0), 1)),
        (json!({"keep": true}), (json!(1), 0)),
        (json!({"done": true}), (json!(0), 0)),
        (json!({"done": false}), (json!(1), 0)),
        (json!({"keep": false}), (json!(0), 1)),
        (json!({"no": true}), (json!(0), 0)),
        (json!({"no": false}), (json!(0), 1)),
    ] {
        assert_eq!(say(&h, &p["ref"], &what), 200);
        assert_eq!(count(&all(&h)), want, "{what}");
    }
}

#[test]
fn what_email_asks() {
    let h = home();
    let st = h.api.store().unwrap();
    fusion_mail::people::ensure(&st).unwrap();
    // nobody's voice is known as the owner's yet: nothing to say
    assert_eq!(all(&h)["waiting"], 0);
    assert_eq!(all(&h)["me_known"], false);
    for p in ["Alex", "Maya", "John"] {
        person(&st, p);
    }
    let (me, maya, john) = (
        ("alex@example.com", Some("Alex")),
        ("maya@example.com", Some("Maya")),
        ("john@example.com", Some("John")),
    );
    let role = |r: &'static str, p: (&'static str, Option<&'static str>)| (r, p.0, p.1);
    let base = 5000;
    email(
        &st,
        base,
        -1,
        &[role("from", maya), role("to", me)],
        "Hi Alex,\n\nCould you send me the address of the hall?\n\nMaya\n\nOn Monday Alex wrote:\n> Could you book the band?\n",
    );
    email(
        &st,
        base + 1,
        -2,
        &[role("from", me), role("to", john)],
        "Hi John,\n\nI'll bring the tent on Saturday.\n\nAlex",
    );
    // from a shop, to a crowd, and long ago
    email(
        &st,
        base + 2,
        -1,
        &[("from", "news@shop.example", None), role("to", me)],
        "Could you send us a review?",
    );
    let crowd: Vec<String> = (0..6).map(|k| format!("p{k}@example.com")).collect();
    let mut to = vec![role("from", maya), role("to", me)];
    to.extend(crowd.iter().map(|a| ("to", a.as_str(), None)));
    email(&st, base + 3, -1, &to, "Could you send me your dates?");
    email(
        &st,
        base + 4,
        -200,
        &[role("from", maya), role("to", me)],
        "Could you send me the old photos?",
    );

    assert_eq!(all(&h)["waiting"], 3);
    let (code, r) = call(&h, "POST /api/todos/look", &[], &json!({}));
    assert_eq!(
        (code, &r["read"], &r["found"]),
        (200, &json!(3), &json!(2)),
        "{r}"
    );
    let v = all(&h);
    assert_eq!(v["waiting"], 0);
    assert_eq!(v["suggested"].as_array().unwrap().len(), 2, "{v}");
    let ask = v["suggested"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["person"] == "Maya")
        .unwrap();
    assert_eq!(ask["source"]["href"], format!("/resource/x{base}"));
    assert_eq!(ask["quote"], "Could you send me the address of the hall?");

    let count = |v: &Value| (v["open"].clone(), v["suggested"].as_array().unwrap().len());
    for (what, want) in [
        (json!({"keep": true}), (json!(1), 1)),
        (json!({"done": true}), (json!(0), 1)),
        (json!({"done": false}), (json!(1), 1)),
        (json!({"keep": false}), (json!(0), 2)),
        (json!({"no": true}), (json!(0), 1)),
    ] {
        assert_eq!(say(&h, &ask["ref"], &what), 200);
        assert_eq!(count(&all(&h)), want, "{what}");
    }
    // looked at again, what the owner put away stays away
    assert_eq!(
        call(&h, "POST /api/todos/look", &[], &json!({})).1["read"],
        0
    );
}
