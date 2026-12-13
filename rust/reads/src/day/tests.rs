//! The day page on a copy of the HTTP fixture's catalogue (invented people and recordings; never real data).

use std::sync::Arc;

use fusion_catalogue::Store;

use super::*;
use crate::py::get;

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
        "day-{}-{}",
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

fn rows(v: &Py, k: &str) -> Vec<Py> {
    match get(v, k) {
        Some(Py::List(l)) => l.clone(),
        _ => panic!("no {k} in {v:?}"),
    }
}

#[test]
fn a_day_shows_what_happened_then() {
    let (_g, st) = fixture();
    // 2026-03-14 12:00 UTC; the day is taken as the 24 hours around it so the time zone doesn't matter here
    let noon = 1_773_489_600.0;
    let (from, to) = (noon - 43_200.0, noon + 43_200.0);
    let mid = i(&ok(db::scalar(&st, "SELECT min(id) FROM media", &[]))).unwrap_or(1);
    exec(&st, "UPDATE media SET birthtime = NULL, mtime_ns = 0", &[]);
    exec(
        &st,
        "UPDATE media SET birthtime = ? WHERE id = ?",
        &[float(noon), int(mid)],
    );
    let e = exec(
        &st,
        "INSERT INTO kg_entities(name, type, key) VALUES ('Zara Invented', 'Person', 'zara invented')",
        &[],
    );
    for k in 0..2 {
        exec(
            &st,
            "INSERT INTO kg_evidence(media_id, entity_id, idx, origin) VALUES (?, ?, ?, 'test')",
            &[int(mid), int(e), int(k)],
        );
    }
    exec(
        &st,
        "INSERT INTO notes(media_id, idx, t, text, created) VALUES (?, 0, 12.5, 'call back', ?)",
        &[int(mid), float(noon + 60.0)],
    );
    // the resources table as fusion-resources makes it (only the columns the day reads)
    exec(
        &st,
        "CREATE TABLE IF NOT EXISTS resources (id INTEGER PRIMARY KEY AUTOINCREMENT, uid TEXT NOT NULL UNIQUE, \
         kind TEXT NOT NULL, media_id INTEGER, name TEXT, title TEXT, mtime_ns INTEGER, dated REAL, \
         state TEXT NOT NULL DEFAULT 'ok', first_seen REAL NOT NULL, updated REAL NOT NULL)",
        &[],
    );
    exec(
        &st,
        "INSERT INTO resources(uid, kind, name, dated, first_seen, updated) VALUES ('d1', 'document', 'Invoice.pdf', ?, 0, 0)",
        &[float(noon + 3600.0)],
    );
    exec(
        &st,
        "INSERT INTO resources(uid, kind, name, dated, first_seen, updated) VALUES ('d2', 'document', 'Older.pdf', ?, 0, 0)",
        &[float(noon - 86_400.0 * 3.0)],
    );
    let home = ok(crate::homes::create(&st, &{
        let mut d = Dict::new();
        db::set(&mut d, "kind", s("area"));
        db::set(&mut d, "name", s("Family"));
        d
    }));
    let hid = get(&home, "id").and_then(i).unwrap_or(0);
    ok(crate::homes::file(
        &st,
        &[format!("m{mid}")],
        Some(hid),
        "you",
    ));
    ok(db::commit(&st));

    let d = ok(day(&st, from, to));
    let recs = rows(&d, "recordings");
    assert_eq!(recs.len(), 1, "{d:?}");
    assert_eq!(get(&recs[0], "target"), Some(&s(format!("m{mid}"))));
    assert_eq!(
        get(&recs[0], "home").and_then(|h| get(h, "name")),
        Some(&s("Family")),
        "shows its home"
    );
    let files = rows(&d, "files");
    assert_eq!(files.len(), 1);
    assert_eq!(get(&files[0], "name"), Some(&s("Invoice.pdf")));
    let people = rows(&d, "people");
    let zara = people
        .iter()
        .find(|p| get(p, "name") == Some(&s("Zara Invented")))
        .unwrap_or_else(|| panic!("heard that day: {people:?}"));
    assert_eq!(get(zara, "mentions").and_then(i), Some(2));
    assert_eq!(rows(&d, "notes").len(), 1);
    // filed today (now), so not on that day
    assert!(rows(&d, "filed").is_empty());
    let prev = get(&d, "prev").and_then(number).unwrap_or(0.0);
    assert!(
        (prev - (noon - 86_400.0 * 3.0)).abs() < 1.0,
        "the day before with something: {prev}"
    );
    assert_eq!(get(&d, "next"), Some(&Py::None));
    // reading made nothing
    let again = ok(day(&st, from, to));
    assert_eq!(get(&again, "counts"), get(&d, "counts"));
}

#[test]
fn days_are_written_as_dates() {
    let (_g, st) = fixture();
    let (a, b) = ok(bounds(&st, "2026-12-13"));
    assert!((b - a - 86_400.0).abs() < 3_700.0, "about a day: {a} {b}");
    assert!(bounds(&st, "13/12/2026").is_err());
    assert!(bounds(&st, "2026-1-3").is_err());
    assert!(day(&st, 10.0, 5.0).is_err());
}
