//! The whole answer, over a small archive of invented things.

use super::*;
use fusion_config::Env;

struct Gone(std::path::PathBuf);
impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn archive(name: &str) -> (Gone, Arc<Api>) {
    let dir = std::env::temp_dir().join(format!("fusion-spotlight-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    let mut env = Env::default();
    for k in ["HOME", "FUSION_HOME", "FUSION_CACHE"] {
        env.set(k, &dir.to_string_lossy());
    }
    let api = Arc::new(Api::new(env, None, None));
    let st = api.store().unwrap();
    for sql in [
        "INSERT INTO media (id, path, name, title, dated) VALUES (1, '/a/launch.m4a', 'launch.m4a', 'Product launch in Lahore', 1.0), \
         (2, '/a/tea.m4a', 'tea.m4a', 'Tea with Sara', 2.0)",
        "INSERT INTO voices (id, name, auto) VALUES (1, 'Sara Malik', 0), (2, 'Person 7', 1)",
        "INSERT INTO speakers (media_id, label, voice_id) VALUES (2, 'A', 1)",
        "INSERT INTO kg_entities (id, name, type, key, hidden) VALUES (5, 'Lahore', 'place', 'lahore', 0), (6, 'Lahori', 'topic', 'lahori', 1), \
         (7, 'Sara', 'topic', 'sara', 0)",
        "INSERT INTO collections (id, name) VALUES (3, 'Launches')",
    ] {
        db::exec(&st, sql, &[]).unwrap();
    }
    (Gone(dir), api)
}

fn found(api: &Arc<Api>, q: &str) -> Vec<Value> {
    let mut l = array(&names(api, q, Day::of(2026, 12, 27).unwrap()).unwrap()["items"]).to_vec();
    l.sort_by(|a, b| {
        b["score"]
            .as_f64()
            .unwrap()
            .total_cmp(&a["score"].as_f64().unwrap())
    });
    l
}

fn keys(l: &[Value]) -> Vec<String> {
    l.iter().map(|i| text(&i["key"])).collect()
}

#[test]
fn everything_is_found_by_its_name() {
    let (_gone, api) = archive("names");
    let l = found(&api, "sara");
    assert_eq!(
        l[0]["key"], "person:Sara Malik",
        "before the topic called Sara: {l:?}"
    );
    assert!(keys(&l).contains(&"thing:7".into()));
    assert_eq!(l[0]["href"], "/people/Sara%20Malik");
    assert_eq!(l[0]["detail"], "Person, in 1 recording");
    assert!(keys(&l).contains(&"file:m2".into()));
    let l = keys(&found(&api, "lahore"));
    assert!(
        l.contains(&"thing:5".into()) && l.contains(&"file:m1".into()),
        "{l:?}"
    );
    assert!(!l.contains(&"thing:6".into()), "a hidden one stays hidden");
    assert!(keys(&found(&api, "launch")).contains(&"collection:3".into()));
    assert!(
        keys(&found(&api, "sarra")).contains(&"person:Sara Malik".into()),
        "a letter too many"
    );
    assert!(found(&api, "zzzzqq").is_empty());
}

#[test]
fn things_are_done_and_sums_are_answered() {
    let (_gone, api) = archive("do");
    assert_eq!(found(&api, "record")[0]["key"], "do:record");
    assert!(keys(&found(&api, "add a document for Sara")).contains(&"do:add-files".into()));
    assert_eq!(found(&api, "12*7")[0]["title"], "84");
    assert_eq!(
        found(&api, "today + 7 days")[0]["title"],
        "Sunday 3 January 2027"
    );
    assert_eq!(found(&api, "who mentioned Lahore?")[0]["key"], "ask");
    let flow = Named {
        names: vec!["Caption videos".into(), "captions".into()],
        item: json!({"key": "flow:captions", "kind": "workflow", "title": "Caption videos", "run": "/workflows?do=run&flow=captions"}),
    };
    let mut out = Found::default();
    app(&Typed::new("run captions"), &[flow], &mut out);
    assert_eq!(keys(&out.items), ["run:flow:captions"]);
    assert_eq!(out.items[0]["href"], "/workflows?do=run&flow=captions");
    // the text is asked for whole: nothing in it can leave the address
    let v = names(&api, "a&b=c#d", Day(0)).unwrap();
    assert!(
        array(&v["more"])
            .iter()
            .any(|i| i["href"] == "/find?q=a%26b%3Dc%23d")
    );
}

#[test]
fn a_mention_is_of_something_with_a_page() {
    let (_gone, api) = archive("mention");
    let today = Day::of(2026, 12, 27).unwrap();
    let of = |q: &str| array(&mentionable(&api, q, today).unwrap()["items"]).to_vec();
    assert!(keys(&of("sara")).contains(&"person:Sara Malik".into()));
    assert!(keys(&of("launch")).contains(&"file:m1".into()));
    assert!(keys(&of("launch")).contains(&"collection:3".into()));
    let friday = of("friday");
    assert_eq!(friday[0]["href"], "/day/2027-01-01", "{friday:?}");
    assert_eq!(keys(&of("25 dec")), ["day:2027-12-25"]);
    // no pages of the app, no settings, nothing to do and no sum
    for q in ["record", "settings", "12*7", "dark mode"] {
        assert!(of(q).is_empty(), "{q}: {:?}", of(q));
    }
    assert_eq!(keys(&of("")), ["day:2026-12-27", "day:2026-12-28"]);
}

#[test]
fn a_mention_is_of_a_to_do_a_birthday_an_email_or_a_folder() {
    let (_gone, api) = archive("mention-kept");
    let st = api.store().unwrap();
    let mut d = pycompat::Dict::new();
    db::set(
        &mut d,
        "text",
        Py::Str("Pack the [@tent](/file/1) for the lake".into()),
    );
    fusion_reads::todos::add(&st, &d).unwrap();
    for sql in [
        "CREATE TABLE person_dates (id INTEGER PRIMARY KEY, voice_id INTEGER, kind TEXT, name TEXT, year INTEGER, month INTEGER, day INTEGER, note TEXT)",
        "INSERT INTO person_dates SELECT 5, id, 'birthday', NULL, NULL, 4, 9, NULL FROM voices WHERE name = 'Sara Malik'",
        "CREATE TABLE IF NOT EXISTS mail_inbox (id INTEGER PRIMARY KEY, subject TEXT, from_name TEXT, resource_id INTEGER, dated REAL)",
        "INSERT INTO chats(id, title, created, updated) VALUES (900, 'Packing for the lake', 1.0, 2.0)",
        "INSERT INTO chat_messages(chat_id, role, content, meta, at) VALUES (900, 'user', 'What do we pack?', '{}', 1.0)",
        "INSERT INTO mail_inbox(id, subject, from_name, dated) VALUES (7, 'Cabin at the lake', 'Tom Baker', 1.0)",
    ] {
        db::exec(&st, sql, &[]).unwrap();
    }
    db::commit(&st).unwrap();
    // (a folder nothing ever pointed to: it gets its id here, and keeps it)
    std::fs::create_dir_all(home(&api).join("added/Trips/Lake trip")).unwrap();
    let of = |q: &str| {
        array(&mentionable(&api, q, Day::of(2026, 12, 27).unwrap()).unwrap()["items"]).to_vec()
    };
    let lake = of("lake");
    for (key, href) in [
        ("todo:1", "/todos/1"),
        ("mail:7", "/inbox?id=7"),
        ("folder:1", "/files?folder=1"),
        ("chat:900", "/chats/900"),
    ] {
        let i = lake
            .iter()
            .find(|i| i["key"] == key)
            .unwrap_or_else(|| panic!("no {key}: {lake:?}"));
        assert_eq!(i["href"], href);
    }
    assert!(
        lake.iter()
            .any(|i| i["title"] == "Pack the @tent for the lake")
    );
    for q in ["sara's birthday", "sara birthday", "birthday"] {
        assert!(keys(&of(q)).contains(&"date:5".into()), "{q}: {:?}", of(q));
    }
}

#[test]
fn nothing_typed_shows_what_was_opened_lately() {
    let (_gone, api) = archive("lately");
    let st = api.store().unwrap();
    db::exec(
        &st,
        "INSERT INTO activity (at, action, media_id) VALUES (1.0, 'view', 1), (2.0, 'play', 2)",
        &[],
    )
    .unwrap();
    assert_eq!(
        keys(&found(&api, ""))[..3],
        ["file:m2", "file:m1", "do:record"]
    );
    let v = names(&api, "", Day(0)).unwrap();
    assert!(array(&v["more"]).is_empty());
}

#[test]
fn only_the_last_question_typed_is_looked_for() {
    assert_eq!(newest("a", || 1), Some(1));
    // while one is being looked for, two more are typed: the first of them is passed over
    let (tell, told) = std::sync::mpsc::channel();
    let first = std::thread::spawn(move || {
        newest("a", || {
            tell.send(()).unwrap();
            std::thread::sleep(Duration::from_millis(400));
            1
        })
    });
    told.recv().unwrap();
    let second = std::thread::spawn(|| newest("a", || 2));
    std::thread::sleep(Duration::from_millis(100));
    let third = std::thread::spawn(|| newest("a", || 3));
    assert_eq!(first.join().unwrap(), Some(1));
    assert_eq!(second.join().unwrap(), None);
    assert_eq!(third.join().unwrap(), Some(3));
}

#[test]
fn hidden_numbers_are_not_shown() {
    fusion_config::screen::set(fusion_config::screen::Screen {
        mask: |t| {
            t.contains("ZQ7719")
                .then(|| t.replace("ZQ7719", "[hidden]"))
        },
        holds: |t| t.contains("ZQ7719"),
        stays: |_| false,
    });
    let mut l = vec![
        json!({"kind": "clip", "title": "ZQ7719", "text": "ZQ7719"}),
        json!({"kind": "entry", "title": "Passport", "text": "it's ZQ7719"}),
        json!({"kind": "clip", "title": "hello", "text": "hello"}),
        json!({"kind": "file", "title": "Passport ZQ7719.jpg", "snippet": [{"t": "No "}, {"t": "ZQ", "hit": true}, {"t": "7719 Sara"}]}),
        json!({"kind": "ask", "title": "Ask Fusion: ZQ7719"}),
    ];
    discreet(&mut l);
    assert_eq!(
        l,
        [
            json!({"kind": "clip", "title": "hello", "text": "hello"}),
            json!({"kind": "file", "title": "Passport [hidden].jpg", "snippet": [{"t": "No [hidden] Sara"}]}),
            json!({"kind": "ask", "title": "Ask Fusion: ZQ7719"}),
        ]
    );
}
