//! To-dos on a copy of the HTTP fixture's catalogue. Everything written is invented.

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
        "todos-{}-{}",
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

fn body(pairs: &[(&str, Py)]) -> Dict {
    let mut d = Dict::new();
    for (k, v) in pairs {
        db::set(&mut d, k, v.clone());
    }
    d
}

fn word(v: &Py, k: &str) -> String {
    get(v, k).map(str_or_empty).unwrap_or_default()
}

fn texts(v: &Py) -> Vec<String> {
    match get(v, "todos") {
        Some(Py::List(all)) => all.iter().map(|t| word(t, "text")).collect(),
        _ => Vec::new(),
    }
}

#[test]
fn nothing_is_made_by_looking() {
    let (_d, st) = fixture();
    assert!(texts(&ok(list(&st, None, true))).is_empty());
    assert!(!ok(SCHEMA.present(&st)));
    assert!(change(&st, "1", &body(&[])).is_err());
    assert!(add(&st, &body(&[("text", s("  "))])).is_err());
}

#[test]
fn sent_twice_is_there_once_and_deleted_stays_deleted() {
    let (_d, st) = fixture();
    let one = body(&[("uid", s("phone0001")), ("text", s(" Buy\ncardamom "))]);
    let a = ok(add(&st, &one));
    assert_eq!(word(&a, "text"), "Buy cardamom");
    // sent again after a lost answer, changed or not
    let again = body(&[("uid", s("phone0001")), ("text", s("Buy tea"))]);
    assert_eq!(word(&ok(add(&st, &again)), "text"), "Buy cardamom");
    assert_eq!(texts(&ok(list(&st, None, false))), ["Buy cardamom"]);
    ok(remove(&st, "phone0001"));
    ok(add(&st, &one));
    assert!(texts(&ok(list(&st, None, true))).is_empty());
    ok(change(
        &st,
        "phone0001",
        &body(&[("deleted", Py::Bool(false))]),
    ));
    assert_eq!(texts(&ok(list(&st, None, true))), ["Buy cardamom"]);
    assert!(add(&st, &body(&[("uid", s("7")), ("text", s("x"))])).is_err());
}

#[test]
fn a_tick_keeps_its_time_and_changes_only_what_it_names() {
    let (_d, st) = fixture();
    let a = ok(add(
        &st,
        &body(&[("text", s("Pay the rent")), ("due", s("2027-02-28"))]),
    ));
    let id = word(&a, "id");
    let ticked = ok(change(&st, &id, &body(&[("done", Py::Bool(true))])));
    let twice = ok(change(&st, &id, &body(&[("done", Py::Bool(true))])));
    assert_eq!(get(&ticked, "done"), get(&twice, "done"));
    assert_eq!(word(&twice, "due"), "2027-02-28");
    assert!(texts(&ok(list(&st, None, false))).is_empty());
    assert_eq!(texts(&ok(list(&st, None, true))), ["Pay the rent"]);
    let open = ok(change(
        &st,
        &id,
        &body(&[("done", Py::Bool(false)), ("due", s(""))]),
    ));
    assert_eq!(get(&open, "due"), Some(&Py::None));
    for bad in ["2027-02-29", "tomorrow", "2027-13-01", "2027-1-1"] {
        assert!(
            change(&st, &id, &body(&[("due", s(bad))])).is_err(),
            "{bad}"
        );
    }
}

#[test]
fn a_home_is_found_as_people_say_it() {
    let (_d, st) = fixture();
    let lost = ok(add(
        &st,
        &body(&[("text", s("Measure the wall")), ("home", s("the kitchen"))]),
    ));
    assert_eq!(word(&lost, "home_missing"), "the kitchen");
    let home = |kind: &str, name: &str, words: &str| {
        ok(homes::create(
            &st,
            &body(&[("kind", s(kind)), ("name", s(name)), ("aliases", s(words))]),
        ))
    };
    let area = home("area", "Kitchen", "");
    let project = home("project", "New kitchen", "the kitchen, kitchen");
    let id = |v: &Py| get(v, "id").and_then(i).unwrap_or(-1);
    let into = |name: &str| {
        let t = ok(add(
            &st,
            &body(&[("text", s("Order tiles")), ("home", s(name))]),
        ));
        (get(&t, "home_id").and_then(i), word(&t, "home_missing"))
    };
    assert_eq!(
        into("KITCHEN!"),
        (Some(id(&area)), String::new()),
        "a name before other words"
    );
    assert_eq!(into("the Kitchen"), (Some(id(&project)), String::new()));
    assert_eq!(texts(&ok(list(&st, Some(id(&project)), false))).len(), 1);
    // its home deleted, a to-do stays; the home back, it's in it again
    let gone = ok(homes::remove(&st, id(&project)));
    let all = ok(list(&st, None, false));
    assert_eq!(texts(&all).len(), 3);
    let Py::Dict(gone) = gone else {
        panic!("{gone:?}")
    };
    ok(homes::restore(&st, &gone));
    assert_eq!(texts(&ok(list(&st, Some(id(&project)), false))).len(), 1);
}
