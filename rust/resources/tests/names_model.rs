//! The names model while it's on its way, while it can't be had, and once it's here: what's read again, and how often.
//! (A test of its own: the model is the whole process's.)

use std::sync::Arc;
use std::sync::atomic::{AtomicU8, Ordering};

use fusion_catalogue::Store;
use fusion_config::{PyError, Result};
use fusion_reads::graph_names::{self, Missing};
use fusion_reads::{db, graph_build};
use fusion_resources::model::{self, Kind, NewResource, NewText, Origin};
use fusion_resources::{reader, schema};

const COMING: u8 = 0;
const AWAY: u8 = 1;
const HERE: u8 = 2;
static MODEL: AtomicU8 = AtomicU8::new(COMING);

fn os(e: std::io::Error) -> PyError {
    PyError::new("OSError", e.to_string())
}

fn count(st: &Store, sql: &str) -> Result<i64> {
    Ok(db::i(&db::scalar(st, sql, &[])?).unwrap_or(-1))
}

fn document(st: &Store, name: &str) -> Result<i64> {
    let mut d = NewResource::new(Kind::Document, Origin::Found);
    d.path = Some(format!("/docs/{name}"));
    d.name = Some(name.into());
    let id = model::add(st, &d)?.0;
    model::add_text(
        st,
        &NewText {
            resource_id: id,
            derivative_id: None,
            kind: "page".into(),
            t0: None,
            page: Some(1),
            lang: None,
            text: "Minutes: Anna Bell met John Bar about the new roof.".into(),
        },
    )?;
    Ok(id)
}

#[test]
fn files_are_read_once_with_the_model_and_not_again() -> Result<()> {
    graph_names::set_model(|texts, _| match MODEL.load(Ordering::Relaxed) {
        COMING => Err(Missing::Coming),
        AWAY => Err(Missing::Away("no network".into())),
        _ => Ok(texts
            .iter()
            .map(|t| vec![[0.9, 0.0, 0.0, 0.0]; t.chars().count()])
            .collect()),
    });
    let dir = std::env::temp_dir().join(format!("fusion-names-model-{}", std::process::id()));
    std::fs::create_dir_all(&dir).map_err(os)?;
    let at = dir.join("pytts.db");
    std::fs::copy(
        concat!(env!("CARGO_MANIFEST_DIR"), "/../fixture/home/pytts.db"),
        &at,
    )
    .map_err(os)?;
    let st = Arc::new(Store::new(&at.to_string_lossy()).and_then(Store::open)?);
    schema::ensure(&st)?;
    let old = document(&st, "old.pdf")?;
    // an older Fusion read this one, and every recording
    db::exec(
        &st,
        "INSERT INTO resource_facts(resource_id, source, producer, data, at) VALUES (?, 'derived', 'graph.document@1', \
         '{}', 0)",
        &[pycompat::Py::Int(old.into())],
    )?;
    db::commit(&st)?;
    let build = || graph_build::catch_up(&st, None, 100, None, false, None).map(|_| ());
    let with_model = "SELECT count(*) FROM kg_files WHERE digest LIKE '% names@1'";
    let dirty = "SELECT count(*) FROM kg_files WHERE dirty = 1";
    let new_fact = "SELECT count(*) FROM resource_facts WHERE producer = 'graph.document@2'";
    let by_rules = "SELECT count(*) FROM resource_facts WHERE data LIKE '%names_by_rules%'";

    // on its way: nothing is read, so nothing is read twice
    build()?;
    reader::graph_backfill(&st, 10)?;
    assert_eq!((count(&st, with_model)?, count(&st, new_fact)?), (0, 0));

    // not to be had: what's new is read by the rules, and what's old is left as it is
    MODEL.store(AWAY, Ordering::Relaxed);
    let new = document(&st, "new.pdf")?;
    build()?;
    let all = count(&st, "SELECT count(*) FROM kg_files")?;
    assert!(all > 0);
    assert_eq!(reader::graph_stale(&st, 10)?, vec![new]);
    reader::graph_backfill(&st, 10)?;
    assert_eq!((count(&st, new_fact)?, count(&st, by_rules)?), (1, 1));
    assert_eq!((count(&st, with_model)?, count(&st, dirty)?), (0, 0));

    // here: each is read with it, once
    MODEL.store(HERE, Ordering::Relaxed);
    build()?;
    assert_eq!((count(&st, with_model)?, count(&st, dirty)?), (all, 0));
    reader::graph_backfill(&st, 10)?;
    assert_eq!((count(&st, new_fact)?, count(&st, by_rules)?), (2, 0));
    let writes = count(&st, "SELECT total_changes()")?;
    build()?;
    reader::graph_backfill(&st, 10)?;
    assert!(count(&st, "SELECT total_changes()")? - writes <= 2);
    drop(st);
    let _ = std::fs::remove_dir_all(&dir);
    Ok(())
}
