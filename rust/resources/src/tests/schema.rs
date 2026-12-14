//! The extension's steps (research/fusion-plan-2026-12-02.md §5): on an empty catalogue, on one at each earlier
//! version, twice in a row, a step cut short, and one at a version above this binary's left untouched. Opening a
//! catalogue and reading make nothing.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use super::{dir, extension_objects, fail, s};
use crate::schema::{self, KEY, OBJECTS, SCHEMA, STEPS};

fn fresh(d: &super::Dir, name: &str) -> Result<Store> {
    Store::new(&d.0.join(name).to_string_lossy())?.open()
}

fn definitions(st: &Store) -> Result<Vec<Vec<Py>>> {
    st.with(|db| {
        Ok(db
            .all(
                "SELECT type, name, tbl_name, sql FROM sqlite_master WHERE name NOT IN \
                 (SELECT name FROM sqlite_master WHERE name LIKE 'segments%' OR name LIKE 'extra_fts%') ORDER BY name",
                &[],
            )?
            .into_iter()
            .map(|r| r.values)
            .collect())
    })
}

#[test]
fn opening_and_reading_make_nothing() -> Result<()> {
    let d = dir("open")?;
    let st = fresh(&d, "a.db")?;
    assert_eq!(extension_objects(&st)?, Vec::<String>::new());
    let here = schema::here(&st)?;
    assert_eq!((here.version, here.fts, here.present()), (0, false, false));
    assert!(!schema::present(&st)?);
    assert_eq!(SCHEMA.version(&st)?, 0);
    assert_eq!(extension_objects(&st)?, Vec::<String>::new());
    // closed and opened again: still nothing
    st.close()?;
    let again = fresh(&d, "a.db")?;
    assert_eq!(extension_objects(&again)?, Vec::<String>::new());
    Ok(())
}

#[test]
fn an_empty_catalogue_comes_up_to_v7() -> Result<()> {
    let d = dir("empty")?;
    let st = fresh(&d, "a.db")?;
    assert_eq!(schema::ensure(&st)?, 7);
    let mut made = extension_objects(&st)?;
    made.sort();
    let mut want: Vec<String> = OBJECTS.iter().map(|x| (*x).to_string()).collect();
    want.sort();
    assert_eq!(made, want);
    let here = schema::here(&st)?;
    assert_eq!((here.version, here.fts), (7, true));
    assert_eq!(
        super::scalar(&st, "SELECT value FROM meta WHERE key = ?", &[s(KEY)])?,
        s("7")
    );
    // the SQL console sees the tables and the view (not the full-text index's own)
    let listed = super::tables(&d.0.join("a.db").to_string_lossy())?;
    for name in [
        "resources",
        "resources_all",
        "derivatives",
        "kg_resource_evidence",
    ] {
        assert!(listed.iter().any(|n| n == name), "{name} in {listed:?}");
    }
    assert!(
        !listed.iter().any(|n| n.starts_with("resource_fts")),
        "{listed:?}"
    );
    Ok(())
}

#[test]
fn each_earlier_version_comes_up_to_the_same_schema_and_twice_is_once() -> Result<()> {
    let d = dir("earlier")?;
    let whole = fresh(&d, "whole.db")?;
    schema::ensure(&whole)?;
    let want = definitions(&whole)?;
    for start in 1..=5 {
        let st = fresh(&d, &format!("from{start}.db"))?;
        let first = SCHEMA.upgrade(&st, start)?;
        assert_eq!(first.version, start);
        assert_eq!(first.ran, (1..=start).collect::<Vec<_>>());
        let done = SCHEMA.ensure(&st)?;
        assert_eq!(done.version, 7);
        assert_eq!(
            done.ran,
            (start + 1..=7).collect::<Vec<_>>(),
            "from v{start}"
        );
        assert!(done.skipped.is_empty());
        assert_eq!(definitions(&st)?, want, "from v{start}");
        // twice in a row: nothing more to do, remembered or not
        assert_eq!(SCHEMA.ensure(&st)?.ran, Vec::<i64>::new());
        SCHEMA.forget(&st);
        let again = SCHEMA.ensure(&st)?;
        assert_eq!((again.version, again.ran.len()), (7, 0));
        assert_eq!(definitions(&st)?, want);
    }
    Ok(())
}

#[test]
fn a_step_cut_short_runs_again_and_every_step_is_idempotent() -> Result<()> {
    let d = dir("cut")?;
    let st = fresh(&d, "a.db")?;
    // each step's SQL run once already (a crash before its version was written), then the steps proper
    for step in STEPS {
        st.with(|db| db.executescript(step.sql))?;
    }
    assert_eq!(SCHEMA.version(&st)?, 0);
    let done = SCHEMA.ensure(&st)?;
    assert_eq!(
        (done.version, done.ran.clone()),
        (7, vec![1, 2, 3, 4, 5, 6, 7])
    );
    // and every statement twice more over a finished catalogue
    for step in STEPS {
        st.with(|db| db.executescript(step.sql))?;
    }
    let other = fresh(&d, "b.db")?;
    schema::ensure(&other)?;
    assert_eq!(definitions(&st)?, definitions(&other)?);
    Ok(())
}

#[test]
fn a_catalogue_above_this_binary_is_left_alone() -> Result<()> {
    let d = dir("newer")?;
    // v8 written by a newer build, its tables not ours: nothing made, nothing changed
    let st = fresh(&d, "a.db")?;
    st.with(|db| {
        db.execute("INSERT INTO meta(key, value) VALUES (?, '8')", &[s(KEY)])?;
        db.commit()
    })?;
    let before = definitions(&st)?;
    let left = SCHEMA.ensure(&st)?;
    assert!(left.newer);
    assert_eq!((left.version, left.ran.len()), (8, 0));
    assert_eq!(schema::ensure(&st)?, 8);
    assert_eq!(definitions(&st)?, before);
    assert_eq!(
        super::scalar(&st, "SELECT value FROM meta WHERE key = ?", &[s(KEY)])?,
        s("8")
    );
    // a v7 catalogue a newer build then moved on: its tables stay as they are
    let st2 = fresh(&d, "b.db")?;
    schema::ensure(&st2)?;
    st2.with(|db| {
        db.execute("UPDATE meta SET value = '9' WHERE key = ?", &[s(KEY)])?;
        db.execute("DROP VIEW resources_all", &[])?;
        db.commit()
    })?;
    SCHEMA.forget(&st2);
    let left2 = SCHEMA.ensure(&st2)?;
    assert!(left2.newer);
    let views = super::scalar(
        &st2,
        "SELECT COUNT(*) FROM sqlite_master WHERE name = 'resources_all'",
        &[],
    )?;
    if views != super::int(0) {
        return Err(fail("a newer catalogue's view was made again"));
    }
    // readers see it as there, at its version
    let here = schema::here(&st2)?;
    assert_eq!(here.version, 9);
    Ok(())
}
