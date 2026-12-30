//! Invented notes only, in a copy of the fixture's catalogue.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Once};

use fusion_catalogue::Store;
use fusion_reads::api::{Api, Reply, Request};
use pycompat::Py;
use serde_json::{Value, json};
use yrs::updates::decoder::Decode;
use yrs::{
    Any, ArrayPrelim, Doc, Map, MapPrelim, Out, ReadTxn, StateVector, Text, TextPrelim, Transact,
    Update,
};

use crate::tree::{self, Brought};
use crate::{files, save, ydoc};

struct Home {
    api: Arc<Api>,
    dir: PathBuf,
    _tmp: tempfile::TempDir,
}

static SET_UP: Once = Once::new();

fn home() -> Home {
    SET_UP.call_once(|| {
        fusion_reads::api::add_handler(crate::api::route);
        fusion_resources::register();
        fusion_files::register();
        crate::register();
    });
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().join("home");
    std::fs::create_dir_all(&dir).unwrap();
    let fx = Path::new(concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home"));
    for f in ["pytts.db", "config.yml"] {
        std::fs::copy(fx.join(f), dir.join(f)).unwrap();
    }
    let mut env = fusion_config::Env::default();
    env.set("HOME", &tmp.path().to_string_lossy());
    env.set("PYTTS_HOME", &dir.to_string_lossy());
    env.set("PYTTS_CACHE", &tmp.path().join("cache").to_string_lossy());
    Home {
        api: Arc::new(Api::new(env, None, None)),
        dir,
        _tmp: tmp,
    }
}

fn ask(h: &Home, route: &str, params: &[(&str, &str)], body: &Value) -> Reply {
    let (method, _) = route.split_once(' ').unwrap();
    let owned = |v: &[(&str, &str)]| -> Vec<(String, String)> {
        v.iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect()
    };
    let req = Request {
        method: method.into(),
        params: owned(params).into_iter().collect(),
        query: owned(params),
        body: body.to_string().into_bytes(),
        ..Request::default()
    };
    fusion_reads::api::handle(&h.api, route, &req)
        .unwrap_or_else(|e| fusion_reads::api::failure(&e, ""))
}

fn call(h: &Home, route: &str, params: &[(&str, &str)], body: &Value) -> (u16, Value) {
    let reply = ask(h, route, params, body);
    let json = match &reply {
        Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn good(h: &Home, route: &str, params: &[(&str, &str)], body: &Value) -> Value {
    let (code, v) = call(h, route, params, body);
    assert_eq!(code, 200, "{route}: {v}");
    v
}

fn new(h: &Home, body: &Value) -> String {
    good(h, "POST /api/my-notes", &[], body)["ref"]
        .as_str()
        .unwrap()
        .to_string()
}

fn st(h: &Home) -> Arc<Store> {
    h.api.store().unwrap()
}

fn note(h: &Home, r: &str) -> tree::Note {
    tree::get(&st(h), r).unwrap()
}

fn titles(v: &Value) -> Vec<&str> {
    v.as_array()
        .unwrap()
        .iter()
        .map(|x| x["title"].as_str().unwrap())
        .collect()
}

/// A page as the editor keeps it: a title, and a block for each (id, flavour, props) in one note.
type Block<'a> = (&'a str, &'a str, &'a [(&'a str, Any)]);
fn page(title: &str, blocks: &[Block]) -> Vec<u8> {
    let doc = Doc::new();
    let map = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    let ids: Vec<&str> = blocks.iter().map(|b| b.0).collect();
    let mut add = |id: &str, flavour: &str, kids: &[&str]| {
        let b = map.insert(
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
    let root = add("root", "affine:page", &["note"]);
    add("note", "affine:note", &ids);
    let made: Vec<_> = blocks.iter().map(|b| add(b.0, b.1, &[])).collect();
    root.insert(&mut txn, "prop:title", TextPrelim::new(title));
    for (b, (_, _, props)) in made.iter().zip(blocks) {
        for (k, v) in *props {
            match (*k, v) {
                ("text", Any::String(t)) => {
                    b.insert(&mut txn, "prop:text", TextPrelim::new(t.to_string()));
                }
                (k, v) => {
                    b.insert(&mut txn, format!("prop:{k}"), v.clone());
                }
            }
        }
    }
    txn.encode_state_as_update_v1(&StateVector::default())
}

fn said(words: &str) -> Vec<(&'static str, Any)> {
    vec![("type", Any::from("text")), ("text", Any::from(words))]
}

/// Types at the end of a block of a page.
fn typed(state: &[u8], id: &str, words: &str) -> Vec<u8> {
    let doc = Doc::new();
    let map = doc.get_or_insert_map("blocks");
    let mut txn = doc.transact_mut();
    txn.apply_update(Update::decode_v1(state).unwrap()).unwrap();
    let Some(Out::YMap(b)) = map.get(&txn, id) else {
        panic!("no block {id}")
    };
    let Some(Out::YText(t)) = b.get(&txn, "prop:text") else {
        panic!("no words in {id}")
    };
    let n = t.len(&txn);
    t.insert(&mut txn, n, words);
    txn.encode_state_as_update_v1(&StateVector::default())
}

fn keep(h: &Home, target: &str, title: &str, state: &[u8], more: &Value) -> (u16, Value) {
    let mut b = json!({"state": save::encode(state), "title": title, "text": "words"});
    for (k, v) in more.as_object().unwrap() {
        b[k] = v.clone();
    }
    call(h, "PUT /api/pages/{target}", &[("target", target)], &b)
}

fn open(h: &Home, target: &str) -> Value {
    good(
        h,
        "GET /api/pages/{target}",
        &[("target", target)],
        &json!({}),
    )
}

fn written(h: &Home, r: &str) -> String {
    std::fs::read_to_string(note(h, r).path).unwrap()
}

#[test]
fn a_note_is_a_file_with_a_page() {
    let h = home();
    let r = new(
        &h,
        &json!({"title": "Garden plan", "text": "Beds along the *south* wall."}),
    );
    let n = note(&h, &r);
    assert!(
        n.path.ends_with(&format!("{}/Garden plan.md", files_dir())),
        "{}",
        n.path
    );
    assert!(written(&h, &r).contains("# Garden plan\n\nBeds along the *south* wall."));

    // opened: the file's words, without its head and its title
    let p = open(&h, &r);
    assert_eq!(p["note"], true);
    assert_eq!(p["markdown"], "Beds along the *south* wall.");
    // nothing was written in it: it still only has a file
    assert!(note(&h, &r).sha.is_empty());

    // written in, and called something else: the page is the note now, and its file follows
    let state = page(
        "Garden plan 2027",
        &[("a", "affine:paragraph", &said("Tomatoes first."))],
    );
    let (code, v) = keep(
        &h,
        &r,
        "Garden plan 2027",
        &state,
        &json!({"sha": p["sha"], "doc_id": p["doc_id"], "by": "w1"}),
    );
    assert_eq!((code, v["state"].is_null()), (200, true), "{v}");
    assert_eq!(note(&h, &r).title, "Garden plan 2027");
    assert!(open(&h, &r)["markdown"].is_null());
    crate::api::write(&h.api, true);
    let now = note(&h, &r);
    assert!(now.path.ends_with("Garden plan 2027.md"), "{}", now.path);
    assert!(!Path::new(&n.path).exists());
    let t = written(&h, &r);
    assert!(
        t.starts_with("---\ntitle: \"Garden plan 2027\"\ncreated: "),
        "{t}"
    );
    assert!(t.contains("# Garden plan 2027\n\nTomatoes first."), "{t}");
    // and it isn't written again for nothing
    assert!(files::write_all(&st(&h), &h.dir, true).unwrap().is_empty());
}

fn files_dir() -> &'static str {
    "added/Notes/My notes"
}

#[test]
fn two_windows_write_in_one_page() {
    let h = home();
    let r = new(&h, &json!({"title": "Shared"}));
    let p = open(&h, &r);
    let base = page(
        "Shared",
        &[
            ("a", "affine:paragraph", &said("One")),
            ("b", "affine:paragraph", &said("Two")),
        ],
    );
    let doc = json!({"sha": p["sha"], "doc_id": p["doc_id"]});
    assert_eq!(keep(&h, &r, "Shared", &base, &doc).0, 200);
    let left = typed(&base, "a", " left");
    let right = typed(&base, "b", " right");
    assert!(keep(&h, &r, "Shared", &left, &doc).1["state"].is_null());
    // the second hadn't seen the first's: it gets both back
    let (_, v) = keep(&h, &r, "Shared", &right, &doc);
    let both = save::decode(v["state"].as_str().unwrap()).unwrap();
    crate::api::write(&h.api, true);
    let t = written(&h, &r);
    assert!(t.contains("One left") && t.contains("Two right"), "{t}");
    // and has it all from then on
    assert!(keep(&h, &r, "Shared", &both, &doc).1["state"].is_null());
}

#[test]
fn a_version_put_back() {
    let h = home();
    let r = new(&h, &json!({"title": "Recipe"}));
    let p = open(&h, &r);
    let doc = json!({"sha": p["sha"], "doc_id": p["doc_id"]});
    let one = page("Recipe", &[("a", "affine:paragraph", &said("Flour"))]);
    keep(&h, &r, "Recipe", &one, &doc);
    keep(
        &h,
        &r,
        "Bread",
        &typed(&ydoc::titled(&one, "Bread").unwrap(), "a", " and water"),
        &doc,
    );
    let t = &[("target", r.as_str())];
    let v = good(&h, "GET /api/pages/{target}/versions", t, &json!({}));
    assert_eq!(titles(&v["versions"]), ["Recipe"]);
    let id = v["versions"][0]["id"].to_string();
    let t = &[("target", r.as_str()), ("id", id.as_str())];
    let v = good(&h, "GET /api/pages/{target}/versions/{id}", t, &json!({}));
    assert_eq!(v["markdown"].as_str().unwrap().trim(), "Flour");
    good(
        &h,
        "POST /api/pages/{target}/versions/{id}/restore",
        t,
        &json!({}),
    );
    assert_eq!(note(&h, &r).title, "Recipe");
    // the window that had it open is told to open it again, and can't undo that by saving
    let (code, v) = keep(&h, &r, "Bread", &one, &doc);
    assert_eq!((code, &v["reopen"]), (409, &json!(true)));
    crate::api::write(&h.api, true);
    assert!(written(&h, &r).contains("Flour\n") && !written(&h, &r).contains("water"));
    // what it was before is a version too
    let v = good(
        &h,
        "GET /api/pages/{target}/versions",
        &[("target", &r)],
        &json!({}),
    );
    assert_eq!(titles(&v["versions"]), ["Bread", "Recipe"]);
}

#[test]
fn a_file_another_program_changed() {
    let h = home();
    let r = new(&h, &json!({"title": "List"}));
    let p = open(&h, &r);
    let doc = json!({"sha": p["sha"], "doc_id": p["doc_id"]});
    let one = page("List", &[("a", "affine:paragraph", &said("Milk"))]);
    keep(&h, &r, "List", &one, &doc);
    crate::api::write(&h.api, true);
    let path = note(&h, &r).path;
    std::fs::write(&path, written(&h, &r).replace("Milk", "Milk and eggs")).unwrap();
    // it's the note now; the page before it is a version
    let p = open(&h, &r);
    assert_eq!(p["markdown"].as_str().unwrap().trim(), "Milk and eggs");
    assert_ne!(p["doc_id"], doc["doc_id"]);
    let v = good(
        &h,
        "GET /api/pages/{target}/versions",
        &[("target", &r)],
        &json!({}),
    );
    assert_eq!(v["versions"].as_array().unwrap().len(), 1);

    // changed in both: neither is lost
    let doc = json!({"sha": p["sha"], "doc_id": p["doc_id"]});
    keep(&h, &r, "List", &one, &doc);
    std::fs::write(&path, "Bread").unwrap();
    crate::api::write(&h.api, true);
    assert!(written(&h, &r).contains("Milk"));
    let other = Path::new(&path).with_file_name("List (changed outside Fusion).md");
    assert_eq!(std::fs::read_to_string(other).unwrap(), "Bread");
}

#[test]
fn the_tree() {
    let h = home();
    let a = new(&h, &json!({"title": "Trips", "icon": "🧳"}));
    let b = new(&h, &json!({"title": "Home"}));
    let c = new(&h, &json!({"title": "Lisbon", "parent": a}));
    let d = new(&h, &json!({"title": "Oslo", "parent": a}));
    let top = good(&h, "GET /api/my-notes", &[], &json!({}));
    assert_eq!(titles(&top["notes"]), ["Trips", "Home"]);
    assert_eq!(
        (&top["notes"][0]["kids"], &top["count"]),
        (&json!(2), &json!(4))
    );
    let patch = |r: &str, b: &Value| call(&h, "PATCH /api/my-notes/{ref}", &[("ref", r)], b);
    // put before another, and under it
    assert_eq!(patch(&d, &json!({"before": c})).0, 200);
    let inside = |r: &str| {
        let v = good(&h, "GET /api/my-notes/{ref}", &[("ref", r)], &json!({}));
        titles(&v["inside"])
            .iter()
            .map(ToString::to_string)
            .collect::<Vec<_>>()
    };
    assert_eq!(inside(&a), ["Oslo", "Lisbon"]);
    patch(&b, &json!({"parent": d}));
    let v = good(&h, "GET /api/my-notes/{ref}", &[("ref", &b)], &json!({}));
    assert_eq!(titles(&v["above"]), ["Trips", "Oslo"]);
    // not into itself
    let (code, v) = patch(&a, &json!({"parent": b}));
    assert_eq!(code, 400, "{v}");
    assert!(v["error"].as_str().unwrap().contains("inside"));
    // a hundred times between the same two still has an order
    for _ in 0..60 {
        patch(&c, &json!({"before": d}));
        patch(&d, &json!({"before": c}));
    }
    assert_eq!(inside(&a), ["Oslo", "Lisbon"]);
    patch(&c, &json!({"starred": true, "icon": "🌉"}));
    let top = good(&h, "GET /api/my-notes", &[], &json!({}));
    assert_eq!(titles(&top["starred"]), ["Lisbon"]);
    let f = good(&h, "GET /api/my-notes/find", &[("q", "lis")], &json!({}));
    assert_eq!(f["items"][0]["where"], "Trips");
}

#[test]
fn what_files_does_to_a_note() {
    let h = home();
    crate::api::follow(&h.api);
    let a = new(&h, &json!({"title": "Trips"}));
    let b = new(&h, &json!({"title": "Oslo", "parent": a, "text": "Trams."}));
    let c = new(&h, &json!({"title": "Food", "parent": b}));
    let roots = || fusion_files::roots::roots(&h.api, &st(&h)).unwrap();
    // another name there is another title here
    fusion_files::change::rename(&st(&h), &roots(), &note(&h, &b).path, "Bergen.md").unwrap();
    let v = good(&h, "GET /api/my-notes/{ref}", &[("ref", &b)], &json!({}));
    assert_eq!(v["title"], "Bergen");
    assert!(note(&h, &b).path.ends_with("Bergen.md"));
    // in the trash there is in the trash here, and what's under it stays
    let e = fusion_files::trash::put(&st(&h), &roots(), &note(&h, &b).path).unwrap();
    let v = good(&h, "GET /api/my-notes/trash", &[], &json!({}));
    assert_eq!(titles(&v["notes"]), ["Bergen"]);
    let v = good(&h, "GET /api/my-notes", &[("under", &a)], &json!({}));
    assert_eq!(titles(&v["notes"]), ["Food"]);
    fusion_files::trash::restore(&st(&h), &e).unwrap();
    let v = good(&h, "GET /api/my-notes", &[("under", &a)], &json!({}));
    let mut t = titles(&v["notes"]);
    t.sort_unstable();
    assert_eq!(t, ["Bergen", "Food"]);
    // and deleted for good there is gone here
    let e = fusion_files::trash::put(&st(&h), &roots(), &note(&h, &c).path).unwrap();
    good(&h, "GET /api/my-notes/trash", &[], &json!({}));
    fusion_files::trash::delete(&st(&h), &e).unwrap();
    let v = good(&h, "GET /api/my-notes/trash", &[], &json!({}));
    assert_eq!(v["notes"], json!([]));
    assert!(tree::find(&st(&h), &c).unwrap().is_none());
}

#[test]
fn trash_and_back() {
    let h = home();
    let a = new(&h, &json!({"title": "Trips"}));
    let b = new(
        &h,
        &json!({"title": "Lisbon", "parent": a, "text": "Trams."}),
    );
    let was = note(&h, &b).path;
    let del = |r: &str, more: &[(&str, &str)]| {
        let mut p = vec![("ref", r)];
        p.extend(more);
        call(&h, "DELETE /api/my-notes/{ref}", &p, &json!({}))
    };
    assert_eq!(del(&a, &[("for_good", "1")]).0, 400);
    assert_eq!(del(&a, &[]).1["notes"], 2);
    assert!(!Path::new(&was).exists());
    let v = good(&h, "GET /api/my-notes/trash", &[], &json!({}));
    assert_eq!(titles(&v["notes"]), ["Trips"]);
    let top = good(&h, "GET /api/my-notes", &[], &json!({}));
    assert_eq!(top["count"], 0);
    let (code, v) = keep(&h, &b, "Lisbon", &page("Lisbon", &[]), &json!({}));
    assert_eq!(code, 400, "{v}");
    good(
        &h,
        "POST /api/my-notes/{ref}/restore",
        &[("ref", &a)],
        &json!({}),
    );
    assert_eq!(note(&h, &b).path, was);
    assert!(written(&h, &b).contains("Trams."));
    assert_eq!(note(&h, &a).kids, 1);
    // for good
    del(&a, &[]);
    assert_eq!(del(&a, &[("for_good", "1")]).1["notes"], 2);
    assert!(tree::find(&st(&h), &b).unwrap().is_none());
    let left: Vec<_> = std::fs::read_dir(h.dir.join("added/.fusion-trash"))
        .unwrap()
        .collect();
    assert!(left.is_empty());
}

#[test]
fn templates_copies_and_today() {
    let h = home();
    let v = good(&h, "GET /api/my-notes/templates", &[], &json!({}));
    assert_eq!(v["built_in"].as_array().unwrap().len(), 8);
    let m = new(&h, &json!({"template": "meeting"}));
    assert_eq!(note(&h, &m).title, tree::UNTITLED);
    assert!(open(&h, &m)["markdown"].as_str().unwrap().contains("- [ ]"));

    // one's own, with its page
    let t = new(&h, &json!({"title": "Day"}));
    let p = open(&h, &t);
    let state = page(
        "Day",
        &[("a", "affine:paragraph", &said("What went well?"))],
    );
    keep(&h, &t, "Day", &state, &json!({"sha": p["sha"]}));
    good(
        &h,
        "PATCH /api/my-notes/{ref}",
        &[("ref", &t)],
        &json!({"template": "day"}),
    );
    let one = good(&h, "POST /api/my-notes/today", &[], &json!({}));
    let two = good(&h, "POST /api/my-notes/today", &[], &json!({}));
    assert_eq!(one["ref"], two["ref"]);
    let r = one["ref"].as_str().unwrap();
    assert_eq!(
        tree::above(&st(&h), &note(&h, r)).unwrap()[0].title,
        "Daily notes"
    );
    let now = save::now(&st(&h), r).unwrap().unwrap();
    assert_eq!(now.title, note(&h, r).title);
    let md = good(
        &h,
        "GET /api/my-notes/{ref}/markdown",
        &[("ref", r)],
        &json!({}),
    );
    assert_eq!(md["markdown"].as_str().unwrap().trim(), "What went well?");
    crate::api::write(&h.api, true);
    assert!(written(&h, r).contains("What went well?"));

    // another day has its own
    let day = |d: &str| call(&h, "POST /api/my-notes/today", &[], &json!({"day": d}));
    let (_, old) = day("2024-02-29");
    assert_eq!(old["title"], "29 February 2024");
    assert_eq!(day("2024-02-29").1["ref"], old["ref"]);
    for wrong in ["2023-02-29", "2024-13-01", "tomorrow", "2024-2-1"] {
        assert_eq!(day(wrong).0, 400, "{wrong}");
    }
    let days = |from: &str, to: &str| {
        good(
            &h,
            "GET /api/my-notes/days",
            &[("from", from), ("to", to)],
            &json!({}),
        )["notes"]
            .clone()
    };
    assert_eq!(days("2024-02-26", "2024-03-03")[0]["day"], "2024-02-29");
    assert_eq!(days("2024-03-01", "2024-03-03"), json!([]));

    // a new one left empty goes; one with words doesn't
    let e = new(&h, &json!({}));
    let leave = |r: &str| {
        good(
            &h,
            "POST /api/my-notes/{ref}/leave",
            &[("ref", r)],
            &json!({}),
        )["gone"]
            .clone()
    };
    assert_eq!(leave(&m), false);
    assert_eq!(leave(&e), true);
    assert!(tree::find(&st(&h), &e).unwrap().is_none());
}

#[test]
fn all_of_them_in_one_list() {
    let h = home();
    let a = new(&h, &json!({"title": "Boat trip"}));
    let b = new(&h, &json!({"title": "50% off", "parent": a}));
    let c = new(&h, &json!({"title": "apples"}));
    let all = |p: &[(&str, &str)]| good(&h, "GET /api/my-notes/all", p, &json!({}));
    let v = all(&[("sort", "title")]);
    assert_eq!(titles(&v["notes"]), ["50% off", "apples", "Boat trip"]);
    assert_eq!(v["notes"][0]["where"], "Boat trip");
    assert_eq!(v["total"], 3);
    let v = all(&[
        ("sort", "title"),
        ("back", "1"),
        ("limit", "1"),
        ("offset", "1"),
    ]);
    assert_eq!(titles(&v["notes"]), ["apples"]);
    assert_eq!(v["total"], 3);
    assert_eq!(titles(&all(&[("q", "0%")])["notes"]), ["50% off"]);
    assert_eq!(all(&[("q", "_")])["total"], 0);

    // narrowed by a tag, a star, where it came from; not one in the trash
    let id = |r: &str| r[1..].parse::<i64>().unwrap();
    let change = fusion_flow::MetaChange {
        tag: vec!["Summer".into()],
        ..Default::default()
    };
    fusion_resources::metadata::change(&st(&h), id(&a), &change, "user").unwrap();
    good(
        &h,
        "PATCH /api/my-notes/{ref}",
        &[("ref", &c)],
        &json!({"starred": true}),
    );
    let v = all(&[("tag", "summer")]);
    assert_eq!(titles(&v["notes"]), ["Boat trip"]);
    assert_eq!(v["kinds"]["tags"][0]["notes"], 1);
    assert_eq!(v["kinds"]["apps"][0]["id"], "own");
    assert_eq!(titles(&all(&[("starred", "1")])["notes"]), ["apples"]);
    assert_eq!(all(&[("app", "own")])["total"], 3);
    assert_eq!(all(&[("app", "notion")])["total"], 0);
    good(&h, "DELETE /api/my-notes/{ref}", &[("ref", &b)], &json!({}));
    assert_eq!(all(&[])["total"], 2);
    assert_eq!(
        call(&h, "GET /api/my-notes/all", &[("sort", "x")], &json!({})).0,
        400
    );
}

#[test]
fn called_something_else_and_added_to() {
    let h = home();
    let r = new(&h, &json!({"title": "Draft", "text": "First."}));
    let patch = |t: &str| {
        good(
            &h,
            "PATCH /api/my-notes/{ref}",
            &[("ref", &r)],
            &json!({"title": t}),
        )["title"]
            .clone()
    };
    assert_eq!(patch("Speech"), "Speech");
    assert!(note(&h, &r).path.ends_with("/Speech.md"));
    assert_eq!(open(&h, &r)["markdown"], "First.");
    let p = open(&h, &r);
    let state = page("Speech", &[("a", "affine:paragraph", &said("First."))]);
    keep(&h, &r, "Speech", &state, &json!({"sha": p["sha"]}));
    assert_eq!(patch("Talk / notes"), "Talk / notes");
    let add = |t: &str| {
        good(
            &h,
            "POST /api/my-notes/{ref}/add",
            &[("ref", &r)],
            &json!({"text": t}),
        )
    };
    add("Remember the slides");
    crate::api::write(&h.api, true);
    let n = note(&h, &r);
    assert!(n.path.ends_with("/Talk notes.md"), "{}", n.path);
    let t = written(&h, &r);
    assert!(
        t.contains("First.") && t.contains("Remember the slides"),
        "{t}"
    );
}

#[test]
fn brought_notes_and_links_between_them() {
    let h = home();
    let store = st(&h);
    let dir = files::root(&h.dir).join("Notion");
    std::fs::create_dir_all(&dir).unwrap();
    let file = |name: &str, t: &str| {
        let p = dir.join(name);
        std::fs::write(&p, t).unwrap();
        let mut r = fusion_resources::model::NewResource::new(
            fusion_resources::model::Kind::Document,
            fusion_resources::model::Origin::Imported,
        );
        r.path = Some(p.to_string_lossy().into_owned());
        r.name = Some(name.into());
        let id = fusion_resources::model::add(&store, &r).unwrap().0;
        files::tell(&store, id, name.trim_end_matches(".md"), None).unwrap();
        id
    };
    let b = file(
        "Budget.md",
        "---\ntitle: \"Budget\"\n---\n\n# Budget\n\nTen.\n",
    );
    let a = file(
        "Trip.md",
        "---\ntitle: \"Trip\"\nfields:\n  \"Cost\": \"10\"\n  \"See\": \"x\"\n---\n\n# Trip\n\n- **Cost:** 10\n- **See:** [Budget](Budget.md)\n\nBy train.\n",
    );
    let line = |key: &str, parent: Option<&str>, resource, title: &str| Brought {
        key: format!("notion:{key}"),
        parent: parent.map(|p| format!("notion:{p}")),
        resource,
        title: title.into(),
        position: 1.0,
    };
    // what's under a note may come before it
    tree::ensure(&store).unwrap();
    let all = [line("b", Some("a"), Some(b), "Budget")];
    assert_eq!(tree::bring(&store, "notion", "Notion", &all).unwrap(), 1);
    let all = [
        line("b", Some("a"), Some(b), "Budget"),
        line("a", None, Some(a), "Trip"),
    ];
    assert_eq!(tree::bring(&store, "notion", "Notion", &all).unwrap(), 1);
    let up: Vec<String> = tree::above(&store, &note(&h, &format!("x{b}")))
        .unwrap()
        .into_iter()
        .map(|n| n.title)
        .collect();
    assert_eq!(up, ["Notion", "Trip"]);
    let r = format!("x{a}");
    let p = open(&h, &r);
    assert_eq!(
        p["markdown"],
        format!("- **See:** [Budget](/notes/x{b}#ref=x{b})\n\nBy train.\n")
    );
    // edited: its link is a link between files again, its columns stay in its head, and its file keeps its name
    let state = page(
        "The trip",
        &[(
            "a",
            "affine:bookmark",
            &[
                ("url", Any::from(format!("/notes/x{b}#ref=x{b}"))),
                ("title", Any::from("Budget")),
            ],
        )],
    );
    keep(&h, &r, "The trip", &state, &json!({"sha": p["sha"]}));
    crate::api::write(&h.api, true);
    assert!(note(&h, &r).path.ends_with("/Notion/Trip.md"));
    let t = written(&h, &r);
    assert!(
        t.contains("\"Cost\": \"10\"") && t.contains("[Budget](Budget.md)"),
        "{t}"
    );
    // taken away with what's under it
    let reply = ask(
        &h,
        "GET /api/my-notes/{ref}/download",
        &[("ref", &r), ("under", "1")],
        &json!({}),
    );
    let Reply::Raw { body, .. } = reply else {
        panic!("not a file")
    };
    let mut z = zip::ZipArchive::new(std::io::Cursor::new(body)).unwrap();
    let mut names: Vec<String> = z.file_names().map(|n| n.unwrap().into_owned()).collect();
    names.sort();
    assert_eq!(names, ["The trip.md", "The trip/Budget.md"]);
    let mut t = String::new();
    std::io::Read::read_to_string(&mut z.by_name("The trip.md").unwrap(), &mut t).unwrap();
    assert!(t.contains("](The%20trip/Budget.md)"), "{t}");
}

#[test]
fn names_for_files() {
    for (t, name) in [
        ("Trip: Lisbon?", "Trip Lisbon"),
        ("a/b\\c", "a b c"),
        ("  ", "Untitled"),
        ("con", "con note"),
        (".hidden.", "hidden"),
        ("Ünïcode ☕", "Ünïcode ☕"),
    ] {
        assert_eq!(files::safe(t), name);
    }
    assert!(files::safe(&"é".repeat(300)).len() <= 150);
}

#[test]
fn a_page_as_markdown() {
    let state = page(
        "T",
        &[
            (
                "h",
                "affine:paragraph",
                &[("type", Any::from("h2")), ("text", Any::from("Plan"))],
            ),
            (
                "t",
                "affine:list",
                &[
                    ("type", Any::from("todo")),
                    ("checked", Any::from(true)),
                    ("text", Any::from("Book")),
                ],
            ),
            (
                "c",
                "affine:code",
                &[
                    ("language", Any::from("rust")),
                    ("text", Any::from("let a = 1;")),
                ],
            ),
        ],
    );
    struct None_;
    impl ydoc::Places for None_ {
        fn link(&mut self, h: &str) -> String {
            h.into()
        }
        fn shown(&mut self, _: &str, _: &str) -> Option<String> {
            None
        }
        fn blob(&mut self, _: &str, _: &str) -> Option<String> {
            None
        }
    }
    let t = ydoc::markdown(&state, &mut None_).unwrap();
    assert_eq!(
        t.trim(),
        "## Plan\n\n- [x] Book\n\n```rust\nlet a = 1;\n```"
    );
    let _ = Py::None;
}

/// What an assistant or an AI app does: some words for others, or all of them, with what was there kept.
#[test]
fn words_changed_from_outside() {
    const WORDS: &str = "POST /api/my-notes/{ref}/words";
    const READ: &str = "GET /api/my-notes/{ref}/markdown";
    let h = home();
    let bold: &[(&str, Any)] = &[(
        "text",
        Any::from("The budget is 40 dollars for café tables."),
    )];
    let again: &[(&str, Any)] = &[
        ("text", Any::from("Ask Nora about the budget")),
        ("type", Any::from("todo")),
    ];
    let r = new(&h, &json!({"title": "The budget", "text": "Begun"}));
    let sha = open(&h, &r)["sha"].clone();
    let state = page(
        "The budget",
        &[("a", "affine:paragraph", bold), ("b", "affine:list", again)],
    );
    keep(
        &h,
        &r,
        "The budget",
        &state,
        &json!({"text": "The budget is 40 dollars for café tables.\nAsk Nora about the budget", "sha": sha}),
    );
    good(
        &h,
        "POST /api/my-notes/{ref}/add",
        &[("ref", &r)],
        &json!({"text": "Paid by June"}),
    );

    // once, with marks from the Markdown left out
    let v = good(
        &h,
        WORDS,
        &[("ref", &r)],
        &json!({"find": "**40 dollars** for café", "with": "**55 dollars** for garden"}),
    );
    assert_eq!((&v["changed"], &v["earlier"]), (&json!(1), &json!("page")));
    // what was added from outside, too
    good(
        &h,
        WORDS,
        &[("ref", &r)],
        &json!({"find": "June", "with": "July"}),
    );
    let said = || {
        good(&h, READ, &[("ref", &r)], &json!({}))["markdown"]
            .as_str()
            .unwrap()
            .to_string()
    };
    assert_eq!(
        said(),
        "The budget is 55 dollars for garden tables.\n\n- [ ] Ask Nora about the budget\n\nPaid by July\n"
    );
    // twice: which one isn't said, so nothing changes
    let (code, v) = call(
        &h,
        WORDS,
        &[("ref", &r)],
        &json!({"find": "budget", "with": "plan"}),
    );
    assert_eq!(code, 400);
    assert!(v["error"].as_str().unwrap().contains("2 times"), "{v}");
    let v = good(
        &h,
        WORDS,
        &[("ref", &r)],
        &json!({"find": "budget", "with": "plan", "every": true}),
    );
    assert_eq!(
        (&v["changed"], &v["title"]),
        (&json!(2), &json!("The budget"))
    );
    assert!(said().contains("Ask Nora about the plan"), "{}", said());
    let (code, _) = call(
        &h,
        WORDS,
        &[("ref", &r)],
        &json!({"find": "nowhere", "with": ""}),
    );
    assert_eq!(code, 400);
    // an open window's own typing goes on beside it
    let (_, back) = keep(&h, &r, "The budget", &typed(&state, "b", "!"), &json!({}));
    assert!(back["state"].is_string(), "{back}");
    assert!(said().contains("55 dollars"), "{}", said());

    // all of it, and back
    let v = good(
        &h,
        WORDS,
        &[("ref", &r)],
        &json!({"text": "# Costs\n\n- Tables"}),
    );
    assert_eq!(v["earlier"], "page");
    assert_eq!(said().trim(), "# Costs\n\n- Tables");
    assert!(open(&h, &r)["markdown"].as_str().unwrap().contains("Costs"));
    let kept = good(
        &h,
        "GET /api/pages/{target}/versions",
        &[("target", &r)],
        &json!({}),
    );
    let id = kept["versions"][0]["id"].to_string();
    good(
        &h,
        "POST /api/pages/{target}/versions/{id}/restore",
        &[("target", &r), ("id", &id)],
        &json!({}),
    );
    assert!(said().contains("55 dollars"), "{}", said());

    // a note nobody has opened yet is only a file, which keeps its own versions
    let f = new(
        &h,
        &json!({"title": "Trip", "text": "Leave at 7_30 on Friday"}),
    );
    let v = good(
        &h,
        WORDS,
        &[("ref", &f)],
        &json!({"find": "Friday", "with": "Saturday"}),
    );
    assert_eq!(v["earlier"], "file");
    good(
        &h,
        WORDS,
        &[("ref", &f)],
        &json!({"text": "Leave on Sunday"}),
    );
    let v = good(&h, READ, &[("ref", &f)], &json!({}));
    assert_eq!(v["markdown"].as_str().unwrap().trim(), "Leave on Sunday");
    let path = note(&h, &f).path;
    let kept = fusion_files::versions::list(&st(&h), Path::new(&path)).unwrap();
    assert_eq!(kept.len(), 2, "{kept:?}");

    // a canvas is one from the start
    let c = new(&h, &json!({"title": "Ideas", "canvas": true}));
    assert_eq!(open(&h, &c)["mode"], "edgeless");
}
