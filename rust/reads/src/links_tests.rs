//! What links to what, on a copy of the HTTP fixture's catalogue. Everything written is invented.

use super::*;
use crate::py::get;

struct Gone(std::path::PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (Gone, Store) {
    let base = std::env::var("TMPDIR")
        .unwrap_or_else(|_| format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default()));
    let dir = std::path::Path::new(&base).join(format!(
        "links-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
    std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
    let st = Store::new(&dir.join("pytts.db").to_string_lossy())
        .and_then(Store::open)
        .unwrap_or_else(|e| panic!("{}", e.message));
    (Gone(dir), st)
}

fn ok<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message))
}

fn run(st: &Store, sql: &str) {
    ok(db::exec(st, sql, &[]));
    ok(db::commit(st));
}

fn body(pairs: &[(&str, &str)]) -> Dict {
    let mut d = Dict::new();
    for (k, v) in pairs {
        set(&mut d, k, s(*v));
    }
    d
}

/// The things linked with it, as `ref what +from +mine`.
fn seen(st: &Store, r: &str) -> Vec<String> {
    let Some(Py::List(all)) = get(&ok(of(st, r)), "links").cloned() else {
        panic!("no links");
    };
    all.iter()
        .map(|l| {
            let word = |k: &str| get(l, k).map(str_or_empty).unwrap_or_default();
            let flag = |k: &str| get(l, k).is_some_and(Py::truthy);
            let mut t = word("ref");
            for (on, w) in [
                (true, word("what")),
                (flag("from"), "+from".into()),
                (flag("mine"), "+mine".into()),
            ] {
                if on && !w.is_empty() {
                    t = format!("{t} {w}");
                }
            }
            t
        })
        .collect()
}

fn todo(st: &Store, text: &str) -> String {
    let t = ok(crate::todos::add(st, &body(&[("text", text)])));
    format!("todo:{}", get(&t, "id").map(Py::to_str).unwrap_or_default())
}

#[test]
fn every_kind_has_an_address_and_back() {
    for (r, path) in [
        ("m12", "/file/12"),
        ("x3", "/resource/x3"),
        ("v5", "/graph/node/v5"),
        ("e7", "/graph/node/e7"),
        ("c3", "/collections/3"),
        ("h2", "/homes/2"),
        ("d1", "/datasets/1"),
        ("tag:to read", "/tags/to%20read"),
        ("day:2027-01-01", "/day/2027-01-01"),
        ("todo:4", "/todos/4"),
        ("event:0123456789abcdef", "/calendar?event=0123456789abcdef"),
        ("date:9", "/birthdays/9"),
        ("mail:31", "/inbox?id=31"),
        ("folder:2", "/files?folder=2"),
        ("chat:6", "/chats/6"),
    ] {
        assert_eq!(path_of(r).as_deref(), Some(path));
        assert_eq!(ref_of(path).as_deref(), Some(r));
    }
    for r in [
        "",
        "m0",
        "z4",
        "m1 ",
        "day:soon",
        "tag:",
        "x1;",
        "m1\n",
        "todo:x",
        "mail:",
        "x1234567890123456789",
    ] {
        assert!(!is_ref(r), "{r:?}");
    }
    assert!(is_ref("r9") && path_of("r9").is_none());
    for (path, r) in [
        ("/file/12?t=30", "m12"),
        ("/notes/x3#ref=x3", "x3"),
        ("/resource/x3?highlight=7", "x3"),
        ("/inbox?id=31&show=all", "mail:31"),
    ] {
        assert_eq!(ref_of(path).as_deref(), Some(r));
    }
    for path in [
        "/",
        "/todos",
        "/inbox",
        "/homes/new",
        "/file/12/x",
        "//a.example",
    ] {
        assert_eq!(ref_of(path), None, "{path}");
    }
}

#[test]
fn what_is_mentioned_in_what_is_written() {
    assert_eq!(
        mentioned(
            "Ask [@Anna Lee](/graph/node/v5) on [@Tea](/file/2?t=4), [@Anna](/graph/node/v5) again. \
             [a page](https://a.example/file/3) /file/9 <a href=\"/todos/4\">@Tent</a>"
        ),
        ["v5", "m2", "todo:4"]
    );
    assert!(mentioned("](/").is_empty() && mentioned("](/é").is_empty());
}

#[test]
fn a_mention_is_seen_from_both_ends() {
    let (_d, st) = fixture();
    assert!(!ok(SCHEMA.present(&st)));
    let before = seen(&st, "v1");
    let t = todo(
        &st,
        "Call [@Hina](/graph/node/v1) about [@the tent](/file/2?t=4)",
    );
    assert_eq!(seen(&st, "v1").len(), before.len() + 1);
    assert_eq!(seen(&st, "v1")[0], format!("{t} to-do +from"));
    assert!(seen(&st, "m2").contains(&format!("{t} to-do +from")));
    assert_eq!(seen(&st, &t), ["v1", "m2"]);
    // v1 is not v11, and a to-do deleted links to nothing
    assert!(!seen(&st, "tag:v").iter().any(|l| l.starts_with(&t)));
    ok(crate::todos::remove(&st, t.trim_start_matches("todo:")));
    assert_eq!(seen(&st, "v1"), before);
    // looking made nothing
    assert!(!ok(SCHEMA.present(&st)));
}

#[test]
fn a_longer_number_is_another_thing() {
    let (_d, st) = fixture();
    todo(&st, "See [@that](/homes/12)");
    assert!(seen(&st, "h1").is_empty());
}

#[test]
fn linked_by_hand_and_taken_off() {
    let (_d, st) = fixture();
    let t = todo(&st, "Pack the tent");
    let both = body(&[("a", &t), ("b", "m2")]);
    let out = ok(link(&st, &both));
    assert!(get(&out, "linked").is_some_and(Py::truthy));
    // again, the other way round, and by its address: still one
    ok(link(&st, &body(&[("a", "/file/2"), ("b", &t)])));
    assert_eq!(seen(&st, &t), ["m2 +mine"]);
    assert!(seen(&st, "m2").contains(&format!("{t} +mine")));
    // mentioned as well, it's one line
    ok(crate::todos::change(
        &st,
        &t[5..],
        &body(&[("text", "Pack [@it](/file/2)")]),
    ));
    assert_eq!(
        seen(&st, "m2")
            .iter()
            .filter(|l| l.starts_with(&t))
            .collect::<Vec<_>>(),
        [&format!("{t} to-do +from +mine")]
    );
    ok(unlink(&st, &body(&[("a", "m2"), ("b", &t)])));
    assert_eq!(seen(&st, &t), ["m2"]);
    for (a, b) in [
        ("m2", "m2"),
        ("m2", "m999"),
        ("m2", "nothing"),
        ("", "m2"),
        ("r1", "m2"),
    ] {
        assert!(link(&st, &body(&[("a", a), ("b", b)])).is_err(), "{a} {b}");
    }
    assert!(of(&st, "").is_err());
}

#[test]
fn a_name_in_the_graph_that_is_a_person_is_the_person() {
    let (_d, st) = fixture();
    run(
        &st,
        "INSERT INTO kg_entities(id, name, type, key, voice_id) VALUES (900, 'Hina', 'person', 'hina-900', 1)",
    );
    let t = todo(&st, "Ring [@Hina](/graph/node/e900)");
    assert!(seen(&st, "v1").contains(&format!("{t} to-do +from")));
    assert_eq!(seen(&st, &t), ["v1"]);
    assert!(link(&st, &body(&[("a", "v1"), ("b", "e900")])).is_err());
}

#[test]
fn birthdays_and_emails_are_things_too() {
    let (_d, st) = fixture();
    run(
        &st,
        "CREATE TABLE person_dates (id INTEGER PRIMARY KEY, voice_id INTEGER, kind TEXT, name TEXT, year INTEGER, \
              month INTEGER, day INTEGER, note TEXT)",
    );
    run(
        &st,
        "INSERT INTO person_dates VALUES (3, 1, 'birthday', NULL, NULL, 4, 9, 'Likes [@this](/file/2)')",
    );
    run(
        &st,
        "CREATE TABLE mail_inbox (id INTEGER PRIMARY KEY, subject TEXT, resource_id INTEGER)",
    );
    run(&st, "INSERT INTO mail_inbox VALUES (8, '', NULL)");
    assert!(seen(&st, "m2").contains(&"date:3 note +from".to_string()));
    let t = todo(
        &st,
        "Answer [@it](/inbox?id=8) before [@the day](/birthdays/3)",
    );
    assert_eq!(seen(&st, "mail:8"), [format!("{t} to-do +from")]);
    // what was written in an email that's been sent
    run(
        &st,
        "CREATE TABLE mail_drafts (id INTEGER PRIMARY KEY, html TEXT, sent_id INTEGER, updated REAL)",
    );
    run(
        &st,
        "INSERT INTO mail_drafts VALUES (1, '<p>See&nbsp;<a href=\"/file/3\">@the &lt;b&gt; tape</a>, <b>s</b>oon.</p><p>Foo</p>', \
              8, 5.0), (2, '<a href=\"/file/3\">@it</a>', NULL, 5.0)",
    );
    assert_eq!(
        seen(&st, "m3")
            .iter()
            .filter(|l| l.contains("mail:") || l.contains(" email"))
            .collect::<Vec<_>>(),
        ["mail:8 email +from"]
    );
    let Some(Py::List(all)) = get(&ok(of(&st, "m3")), "links").cloned() else {
        panic!("no links");
    };
    assert!(all.iter().any(
        |l| get(l, "said").map(str_or_empty).as_deref() == Some("See @the <b> tape, soon. Foo")
    ));
    let names = ok(crate::fieldsets::resolve(
        &st,
        &["date:3".into(), "mail:8".into(), t],
    ));
    let name = |r: &str| names.get(r).and_then(|n| get(n, "name")).map(Py::to_str);
    assert!(name("date:3").is_some_and(|n| n.ends_with("’s birthday")));
    assert_eq!(name("mail:8").as_deref(), Some("Email with no subject"));
}

#[test]
fn a_to_do_reads_plainly_everywhere_and_keeps_its_links() {
    let (_d, st) = fixture();
    let written = "Call [@Hina](/graph/node/v1) back";
    let t = ok(crate::todos::add(&st, &body(&[("text", written)])));
    let word = |v: &Py, k: &str| get(v, k).map(str_or_empty).unwrap_or_default();
    assert_eq!(
        (word(&t, "text").as_str(), word(&t, "written").as_str()),
        ("Call @Hina back", written)
    );
    // a phone ticks it, sending back the words it was given
    let id = word(&t, "id");
    let t = ok(crate::todos::change(
        &st,
        &id,
        &body(&[("text", "Call @Hina back"), ("due", "2027-01-31")]),
    ));
    assert_eq!(word(&t, "written"), written);
    let t = ok(crate::todos::change(
        &st,
        &id,
        &body(&[("text", "Call them back")]),
    ));
    assert_eq!(
        (word(&t, "text").as_str(), get(&t, "written").is_none()),
        ("Call them back", true)
    );
}

#[test]
fn a_caption_links_what_it_names() {
    let (_gone, st) = fixture();
    run(
        &st,
        "UPDATE media SET description = 'With [@Foo](/graph/node/v1)' WHERE id = (SELECT MIN(id) FROM media)",
    );
    run(
        &st,
        "CREATE TABLE IF NOT EXISTS resource_facts (resource_id INTEGER, source TEXT, producer TEXT, data TEXT, \
         confidence REAL, at REAL)",
    );
    run(
        &st,
        r#"INSERT INTO resource_facts(resource_id, source, producer, data, at) VALUES
           (7, 'user', 'user', '{"description": "Lunch with [@Foo](/graph/node/v1)"}', 1),
           (8, 'embedded', 'scan', '{"description": "Lunch with [@Foo](/graph/node/v1)"}', 1)"#,
    );
    let said = seen(&st, "v1");
    assert!(
        said.iter()
            .any(|l| l.starts_with('m') && l.contains("caption")),
        "{said:?}"
    );
    assert!(!said.iter().any(|l| l.starts_with("x8")), "{said:?}");
}
