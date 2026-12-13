//! Homes on a copy of the HTTP fixture's catalogue (invented people Hina, Ali, Sara; never real data), with invented
//! graph things and topics added.

use std::sync::Arc;

use fusion_catalogue::Store;

use super::*;
use crate::py::{get, strs};

struct Gone(std::path::PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (Gone, Arc<Store>) {
    let base = std::env::var("TMPDIR")
        .unwrap_or_else(|_| format!("{}/scratch/tmp", std::env::var("HOME").unwrap_or_default()));
    let dir = std::path::Path::new(&base).join(format!(
        "homes-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
    std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
    let st = Store::new(&dir.join("pytts.db").to_string_lossy())
        .and_then(Store::open)
        .unwrap_or_else(|e| panic!("{}", e.message));
    (Gone(dir), Arc::new(st))
}

fn ok<T>(r: Result<T>) -> T {
    r.unwrap_or_else(|e| panic!("{}: {}", e.kind, e.message))
}

fn exec(st: &Store, sql: &str, args: &[Py]) -> i64 {
    ok(db::exec(st, sql, args)).lastrowid
}

fn body(pairs: &[(&str, Py)]) -> Dict {
    let mut d = Dict::new();
    for (k, v) in pairs {
        db::set(&mut d, k, v.clone());
    }
    d
}

fn num(v: &Py, k: &str) -> i64 {
    get(v, k).and_then(i).unwrap_or(-1)
}

/// An invented graph thing mentioned `n` times in the first recording.
fn thing(st: &Store, name: &str, typ: &str, n: i64) -> i64 {
    let e = exec(
        st,
        "INSERT INTO kg_entities(name, type, key) VALUES (?, ?, ?)",
        &[s(name), s(typ), s(fold(name))],
    );
    let mid = i(&ok(db::scalar(st, "SELECT min(id) FROM media", &[]))).unwrap_or(1);
    for k in 0..n {
        exec(
            st,
            "INSERT INTO kg_evidence(media_id, entity_id, idx, origin) VALUES (?, ?, ?, 'test')",
            &[int(mid), int(e), int(k)],
        );
    }
    e
}

#[test]
fn nothing_is_made_until_a_home_is() {
    let (_g, st) = fixture();
    let o = ok(overview(&st));
    assert_eq!(get(&o, "homes"), Some(&Py::List(Vec::new())));
    assert!(!ok(SCHEMA.present(&st)), "a read made the tables");
    assert_eq!(get(&ok(home_of(&st, "m1")), "home"), Some(&Py::None));
    ok(needs(&st, None, 10, 0));
    assert!(!ok(SCHEMA.present(&st)), "Needs a home made the tables");
    ok(create(
        &st,
        &body(&[("kind", s("area")), ("name", s("Family"))]),
    ));
    assert!(ok(SCHEMA.present(&st)));
}

#[test]
fn homes_are_made_edited_and_checked() {
    let (_g, st) = fixture();
    let p = ok(create(
        &st,
        &body(&[("kind", s("project")), ("name", s("Train Punjabi Whisper"))]),
    ));
    assert_eq!(get(&p, "status"), Some(&s("active")));
    assert_eq!(num(&p, "review_every_days"), REVIEW_DAYS);
    let pid = num(&p, "id");
    let bad = create(&st, &body(&[("kind", s("goal")), ("name", s("x"))]));
    assert!(bad.is_err_and(|e| e.kind == "ValueError"));
    let dup = create(
        &st,
        &body(&[("kind", s("project")), ("name", s("train punjabi whisper"))]),
    );
    assert!(dup.is_err_and(|e| e.message.contains("already")));
    let a = ok(create(
        &st,
        &body(&[
            ("kind", s("area")),
            ("name", s("Work")),
            ("aliases", s("office, job")),
        ]),
    ));
    assert_eq!(
        get(&a, "aliases"),
        Some(&Py::List(vec![s("office"), s("job")]))
    );
    let aid = num(&a, "id");
    let p = ok(edit(&st, pid, &body(&[("parent_id", int(aid))])));
    assert_eq!(num(&p, "parent_id"), aid);
    // a home can't sit inside itself
    let looped = edit(&st, aid, &body(&[("parent_id", int(pid))]));
    assert!(looped.is_err_and(|e| e.message.contains("inside itself")));
    let p = ok(edit(
        &st,
        pid,
        &body(&[("status", s("done")), ("archived", Py::Bool(true))]),
    ));
    assert_eq!(get(&p, "archived"), Some(&Py::Bool(true)));
    assert_eq!(
        get(&p, "next_review"),
        Some(&Py::None),
        "a done project isn't due"
    );
}

#[test]
fn a_project_comes_due_and_is_reviewed() {
    let (_g, st) = fixture();
    let p = ok(create(
        &st,
        &body(&[
            ("kind", s("project")),
            ("name", s("Kitchen")),
            ("review_every_days", int(3)),
        ]),
    ));
    let id = num(&p, "id");
    exec(
        &st,
        "UPDATE homes SET created = ? WHERE id = ?",
        &[Py::Float(now() - 4.0 * DAY), int(id)],
    );
    let o = ok(overview(&st));
    assert_eq!(num(&o, "due"), 1);
    let h = ok(reviewed(&st, id));
    assert_eq!(get(&h, "due"), Some(&Py::Bool(false)));
    assert_eq!(num(&ok(overview(&st)), "due"), 0);
}

#[test]
fn recordings_take_their_home_from_their_topics() {
    let (_g, st) = fixture();
    let whisper = thing(&st, "Whisper fine-tuning", "Concept", 3);
    let dubai = thing(&st, "Dubai trip", "Event", 1);
    let p = num(
        &ok(create(
            &st,
            &body(&[("kind", s("project")), ("name", s("Train Whisper"))]),
        )),
        "id",
    );
    let a = num(
        &ok(create(
            &st,
            &body(&[("kind", s("area")), ("name", s("Travel"))]),
        )),
        "id",
    );
    ok(file(&st, &[format!("e{whisper}")], Some(p), "you"));
    ok(file(&st, &[format!("e{dubai}")], Some(a), "you"));
    let mid = i(&ok(db::scalar(&st, "SELECT min(id) FROM media", &[]))).unwrap_or(1);
    let of = ok(home_of(&st, &format!("m{mid}")));
    assert_eq!(get(&of, "how"), Some(&s("topics")));
    assert_eq!(
        get(&of, "home").map(|h| num(h, "id")),
        Some(p),
        "3 mentions beat 1"
    );
    // filed by hand wins
    ok(file(&st, &[format!("m{mid}")], Some(a), "you"));
    let of = ok(home_of(&st, &format!("m{mid}")));
    assert_eq!(get(&of, "how"), Some(&s("filed")));
    // the page: filed things, the recording about it, the people heard in it
    let pg = ok(page(&st, p, 50));
    let Some(Py::List(filed)) = get(&pg, "filed") else {
        panic!("no filed list")
    };
    assert_eq!(filed.len(), 1);
    assert_eq!(get(&filed[0], "name"), Some(&s("Whisper fine-tuning")));
    assert_eq!(
        get(&filed[0], "href"),
        Some(&s(format!("/datasets/topic/e{whisper}")))
    );
    let Some(Py::List(recs)) = get(&pg, "recordings") else {
        panic!("no recordings")
    };
    assert_eq!(recs.len(), 1);
    assert_eq!(num(&recs[0], "mentions"), 3);
    // unfiled: back to nothing
    let un = ok(file(&st, &[format!("e{whisper}")], None, "you"));
    let Some(Py::List(rows)) = get(&un, "filed") else {
        panic!("no answer")
    };
    assert_eq!(num(&rows[0], "before"), p, "Undo knows where it was");
}

#[test]
fn needs_a_home_lists_and_guesses() {
    let (_g, st) = fixture();
    let had = get(&ok(needs(&st, Some("e"), 1, 0)), "total")
        .and_then(i)
        .unwrap_or(0);
    let whisper = thing(&st, "Whisper fine-tuning", "Concept", 5);
    let lora = thing(&st, "LoRA adapters", "Concept", 1);
    thing(&st, "Tuesday", "Date", 1); // never a topic
    exec(
        &st,
        "INSERT INTO kg_relations(src, dst, type) VALUES (?, ?, 'part_of')",
        &[int(lora), int(whisper)],
    );
    let before = ok(needs(&st, None, 50, 0));
    let n0 = num(&before, "total");
    assert!(n0 >= 2);
    assert_eq!(
        get(&before, "counts").map(|c| num(c, "e")),
        Some(had + 2),
        "dates aren't topics"
    );
    let p = num(
        &ok(create(
            &st,
            &body(&[
                ("kind", s("project")),
                ("name", s("Whisper")),
                ("aliases", strs(&["speech model"])),
            ]),
        )),
        "id",
    );
    let after = ok(needs(&st, Some("e"), 50, 0));
    let Some(Py::List(items)) = get(&after, "items") else {
        panic!("no items")
    };
    let pick = |items: &[Py], e: i64| {
        items
            .iter()
            .find(|x| get(x, "target") == Some(&s(format!("e{e}"))))
            .cloned()
            .unwrap_or_else(|| panic!("e{e} isn't listed"))
    };
    let first = &pick(items, whisper);
    let sug = get(first, "suggested").cloned().unwrap_or(Py::None);
    assert_eq!(num(&sug, "home_id"), p);
    assert_eq!(get(&sug, "by"), Some(&s("alias")));
    // LoRA has no word in common, but it's part of Whisper fine-tuning: once that's filed, the graph suggests
    ok(file(&st, &[format!("e{whisper}")], Some(p), "you"));
    let after = ok(needs(&st, Some("e"), 50, 0));
    let Some(Py::List(items)) = get(&after, "items") else {
        panic!("no items")
    };
    let sug = get(&pick(items, lora), "suggested")
        .cloned()
        .unwrap_or(Py::None);
    assert_eq!(get(&sug, "by"), Some(&s("graph")));
    let done = ok(file_suggested(&st, 100));
    assert_eq!(num(&done, "filed"), 1);
    assert_eq!(num(&ok(needs(&st, Some("e"), 50, 0)), "total"), had);
    assert!(needs(&st, Some("zz"), 5, 0).is_err());
}

#[test]
fn a_deleted_home_comes_back_with_undo() {
    let (_g, st) = fixture();
    let whisper = thing(&st, "Whisper", "Concept", 1);
    let a = num(
        &ok(create(
            &st,
            &body(&[("kind", s("area")), ("name", s("Work"))]),
        )),
        "id",
    );
    let p = num(
        &ok(create(
            &st,
            &body(&[
                ("kind", s("project")),
                ("name", s("Fusion")),
                ("parent_id", int(a)),
            ]),
        )),
        "id",
    );
    let r = num(
        &ok(create(
            &st,
            &body(&[
                ("kind", s("resource")),
                ("name", s("Papers")),
                ("parent_id", int(p)),
            ]),
        )),
        "id",
    );
    ok(file(&st, &[format!("e{whisper}")], Some(p), "you"));
    let gone = ok(remove(&st, p));
    // its resource moved up to the area, its topic needs a home again
    assert_eq!(num(&ok(edit(&st, r, &Dict::new())), "parent_id"), a);
    assert_eq!(
        get(&ok(home_of(&st, &format!("e{whisper}"))), "how"),
        Some(&Py::None)
    );
    let Py::Dict(gone) = gone else {
        panic!("not a dict")
    };
    let back = ok(restore(&st, &gone));
    assert_eq!(num(&back, "id"), p);
    assert_eq!(num(&ok(edit(&st, r, &Dict::new())), "parent_id"), p);
    let of = ok(home_of(&st, &format!("e{whisper}")));
    assert_eq!(get(&of, "home").map(|h| num(h, "id")), Some(p));
    assert!(restore(&st, &gone).is_err(), "it's there already");
}

#[test]
fn homes_come_from_topics_and_projects_once() {
    let (_g, st) = fixture();
    ok(fusion_catalogue::extend::Schema {
        key: "test_onto",
        steps: &[fusion_catalogue::extend::Step {
            version: 1,
            sql: "CREATE TABLE IF NOT EXISTS onto_topics (id INTEGER PRIMARY KEY, name TEXT NOT NULL, parent_id \
                  INTEGER, definition TEXT, area TEXT, keywords TEXT, state TEXT NOT NULL DEFAULT 'proposed', by TEXT, \
                  created REAL, updated REAL);",
            tolerate: false,
        }],
        columns: &[],
    }
    .ensure(&st));
    for (name, area) in [
        ("Family", "area"),
        ("Recipes", "resource"),
        ("Old house", "archive"),
        ("Loose idea", ""),
    ] {
        exec(
            &st,
            "INSERT INTO onto_topics(name, area, state) VALUES (?, NULLIF(?, ''), 'accepted')",
            &[s(name), s(area)],
        );
    }
    thing(&st, "Fusion app", "Project", 1);
    let o = ok(overview(&st));
    let seed_counts = get(&o, "seed").cloned().unwrap_or(Py::None);
    assert_eq!(
        (num(&seed_counts, "topics"), num(&seed_counts, "projects")),
        (3, 1)
    );
    let first = ok(seed(&st));
    assert_eq!((num(&first, "made"), num(&first, "filed")), (4, 4));
    let again = ok(seed(&st));
    assert_eq!(
        (num(&again, "made"), num(&again, "filed")),
        (0, 0),
        "safe to run twice"
    );
    let homes = ok(db::all(
        &st,
        "SELECT kind, name, archived FROM homes ORDER BY name",
        &[],
    ));
    let old = homes
        .iter()
        .find(|h| at(h, "name") == &s("Old house"))
        .unwrap_or_else(|| panic!("no Old house"));
    assert_eq!(at(old, "kind"), &s("resource"));
    assert!(at(old, "archived").truthy());
    let o = ok(overview(&st));
    let seed_counts = get(&o, "seed").cloned().unwrap_or(Py::None);
    assert_eq!(
        (num(&seed_counts, "topics"), num(&seed_counts, "projects")),
        (0, 0)
    );
}

#[test]
fn targets_are_checked() {
    assert_eq!(ok(parse("e7")), Target::Row('e', 7));
    assert_eq!(ok(parse(" f:daily ")), Target::Workflow("daily".into()));
    for bad in ["", "q3", "e0", "e-1", "f:", "x"] {
        assert!(parse(bad).is_err(), "{bad} passed");
    }
    assert_eq!(fold("  Ali's  Café-Trip!"), "ali s café trip");
}

#[test]
fn the_ai_guesses_once_until_homes_change() {
    let (_g, st) = fixture();
    let st = &*st;
    let recipes = ok(create(
        st,
        &body(&[("kind", s("resource")), ("name", s("Recipes"))]),
    ));
    let rid = num(&recipes, "id");
    let biryani = thing(st, "Biryani", "Concept", 3);
    let tax = thing(st, "Quarterly tax return", "Concept", 2);
    let calls = std::cell::Cell::new(0);
    let seen = std::cell::RefCell::new(String::new());
    let mut ask = |_: &str, user: &str| -> Result<String> {
        calls.set(calls.get() + 1);
        *seen.borrow_mut() = user.to_string();
        // number the lines the way they were sent: find Biryani's
        let n = user
            .lines()
            .skip_while(|l| *l != "Things:")
            .skip(1)
            .position(|l| l.contains("Biryani"))
            .map_or(0, |p| p + 1);
        Ok(format!(
            "```json\n{{\"items\": [{{\"n\": {n}, \"home\": {rid}, \"sure\": 0.9, \"why\": \"a dish\"}}, {{\"n\": 99, \"home\": 1}}]}}\n```"
        ))
    };
    let out = ok(ai_round(st, &mut ask, "test-model", 5, None));
    assert_eq!(num(&out, "guessed"), 1, "{out:?}");
    assert!(num(&out, "asked") >= 2);
    assert!(seen.borrow().contains("Recipes (resource)"));
    let first = calls.get();
    // asked again: nothing new to ask until the homes change
    let again = ok(ai_round(st, &mut ask, "test-model", 5, None));
    assert_eq!(num(&again, "asked"), 0);
    assert_eq!(calls.get(), first);
    // Needs a home shows the guess, and "put every guess" files it
    let n = ok(needs(st, Some("e"), 200, 0));
    let items = match get(&n, "items") {
        Some(Py::List(x)) => x.clone(),
        _ => Vec::new(),
    };
    let b = items
        .iter()
        .find(|x| get(x, "target").map(Py::to_str) == Some(format!("e{biryani}")))
        .unwrap_or_else(|| panic!("biryani in {n:?}"));
    let sug = get(b, "suggested").cloned().unwrap_or(Py::None);
    assert_eq!(get(&sug, "by").map(Py::to_str).as_deref(), Some("ai"));
    assert_eq!(num(&sug, "home_id"), rid);
    let t = items
        .iter()
        .find(|x| get(x, "target").map(Py::to_str) == Some(format!("e{tax}")));
    assert!(t.is_some_and(|x| get(x, "suggested").is_none_or(|v| matches!(v, Py::None))));
    ok(file_suggested(st, 500));
    let of = ok(home_of(st, &format!("e{biryani}")));
    assert_eq!(num(get(&of, "home").unwrap_or(&Py::None), "id"), rid);
    // a new home: the rest are asked again
    std::thread::sleep(std::time::Duration::from_millis(20));
    ok(create(
        st,
        &body(&[("kind", s("area")), ("name", s("Money"))]),
    ));
    let after = ok(ai_round(st, &mut ask, "test-model", 1, None));
    assert!(num(&after, "asked") >= 1, "{after:?}");
}

#[test]
fn the_daily_pass_runs_once_a_day() {
    let (_g, st) = fixture();
    let st = &*st;
    assert!(ok(crate::graph_review::organise_due(st)));
    assert!(!ok(crate::graph_review::organise_due(st)));
    ok(db::exec(
        st,
        "UPDATE kg_meta SET value = ? WHERE key = 'organise_at'",
        &[Py::Float(crate::graph::now() - 90_000.0)],
    ));
    ok(db::commit(st));
    assert!(ok(crate::graph_review::organise_due(st)));
}
