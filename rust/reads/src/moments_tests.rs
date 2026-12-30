//! Clips on a copy of the HTTP fixture's catalogue. Everything written is invented.

use super::*;

struct Gone(std::path::PathBuf);

impl Drop for Gone {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn fixture() -> (Gone, Store) {
    let dir = std::env::temp_dir().join(format!(
        "moments-{}-{}",
        std::process::id(),
        fastrand::u32(..)
    ));
    std::fs::create_dir_all(&dir).unwrap_or_else(|e| panic!("{e}"));
    let src = concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db");
    std::fs::copy(src, dir.join("pytts.db")).unwrap_or_else(|e| panic!("{e}"));
    let st = open(&dir);
    (Gone(dir), st)
}

fn open(dir: &std::path::Path) -> Store {
    ok(Store::new(&dir.join("pytts.db").to_string_lossy()).and_then(Store::open))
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

fn word(d: &Dict, k: &str) -> String {
    str_or_empty(at(d, k))
}

fn time(d: &Dict, k: &str) -> f64 {
    number(at(d, k)).unwrap_or(-1.0)
}

fn clip(t0: f64, t1: f64) -> Dict {
    body(&[
        ("media_id", int(1)),
        ("t0", Py::Float(t0)),
        ("t1", Py::Float(t1)),
    ])
}

#[test]
fn nothing_is_made_by_looking() {
    let (_d, st) = fixture();
    assert!(ok(all(&st, None, "")).is_empty());
    assert!(ok(get(&st, 1)).is_none());
    assert!(!ok(SCHEMA.present(&st)));
    assert!(edit(&st, 1, &body(&[])).is_err());
    assert!(delete(&st, 1).is_err());
}

#[test]
fn a_clip_is_kept_changed_and_deleted() {
    let (dir, st) = fixture();
    let a = ok(add(&st, &clip(1.0, 4.0)));
    // with no name it's called what's said there, and never nothing
    assert!(!word(&a, "title").is_empty());
    assert_eq!(word(&a, "ref"), format!("k{}", word(&a, "id")));
    let id = i(at(&a, "id")).unwrap_or_default();
    st.close().unwrap_or_else(|e| panic!("{}", e.message));

    // it's there when Fusion starts again
    let st = open(&dir.0);
    let kept = ok(all(&st, Some(1), ""));
    assert_eq!(kept.len(), 1);
    assert_eq!((time(&kept[0], "t0"), time(&kept[0], "t1")), (1.0, 4.0));
    assert!(ok(all(&st, Some(2), "")).is_empty());

    let b = ok(edit(
        &st,
        id,
        &body(&[("title", s("The pier")), ("t0", Py::Float(2.0))]),
    ));
    assert_eq!(
        (word(&b, "title").as_str(), time(&b, "t0"), time(&b, "t1")),
        ("The pier", 2.0, 4.0)
    );
    assert_eq!(ok(all(&st, None, "PIER")).len(), 1);
    assert!(ok(all(&st, None, "lighthouse")).is_empty());
    // a name can be changed, not taken away
    let c = ok(edit(&st, id, &body(&[("title", s("  "))])));
    assert_eq!(word(&c, "title"), "The pier");

    ok(delete(&st, id));
    st.close().unwrap_or_else(|e| panic!("{}", e.message));
    assert!(ok(all(&open(&dir.0), None, "")).is_empty());
}

#[test]
fn a_clip_stays_inside_its_recording() {
    let (_d, st) = fixture();
    let long = ok(add(&st, &clip(-3.0, 1e9)));
    let end = time(&long, "duration");
    assert!(end > 0.0);
    assert_eq!((time(&long, "t0"), time(&long, "t1")), (0.0, end));
    for (t0, t1) in [
        (4.0, 1.0),
        (2.0, 2.0),
        (end + 1.0, end + 5.0),
        (f64::NAN, 2.0),
    ] {
        assert!(add(&st, &clip(t0, t1)).is_err(), "{t0} {t1}");
    }
    assert!(add(&st, &body(&[("media_id", int(1))])).is_err());
    let nowhere = body(&[
        ("media_id", int(987_654)),
        ("t0", Py::Float(0.0)),
        ("t1", Py::Float(1.0)),
    ]);
    assert!(add(&st, &nowhere).is_err());
}

#[test]
fn a_recording_forgotten_takes_its_clips() {
    let (_d, st) = fixture();
    ok(add(&st, &clip(1.0, 4.0)));
    ok(db::exec(&st, "DELETE FROM media WHERE id = 1", &[]));
    ok(db::commit(&st));
    assert!(ok(all(&st, None, "")).is_empty());
}
