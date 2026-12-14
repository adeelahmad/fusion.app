//! Salvage keeps the extension's tables: a damaged catalogue copied row by row into a new file (dbcare `copy_rows`)
//! gets `fusion_resources` made there too when it had it, its rows, its full-text index (rebuilt by the triggers as
//! the text is copied), its version and its ids' counter.

use fusion_catalogue::Store;
use fusion_config::Result;

use super::{dir, int, s, scalar};
use crate::model::{self, Kind, NewText, Origin, Source};
use crate::schema::{self, KEY};

#[test]
fn salvage_keeps_the_resources() -> Result<()> {
    crate::register();
    let d = dir("salvage")?;
    let db = d.0.join("pytts.db").to_string_lossy().into_owned();
    let st = Store::new(&db)?.open()?;
    st.with(|c| {
        c.execute(
            "INSERT INTO media(id, path, name, first_seen, updated) VALUES (3, '/r/a.wav', 'a.wav', 1, 1)",
            &[],
        )?;
        c.commit()
    })?;
    let link = model::for_media(&st, 3)?;
    let mut ids = Vec::new();
    for name in ["a.pdf", "b.pdf", "c.pdf"] {
        let mut r = model::NewResource::new(Kind::Document, Origin::Found);
        r.path = Some(format!("/docs/{name}"));
        ids.push(model::add(&st, &r)?.0);
    }
    model::write_facts(
        &st,
        ids[0],
        Source::Embedded,
        "doc.meta@1",
        &super::json(r#"{"title": "Alpha"}"#)?,
        None,
    )?;
    model::add_text(
        &st,
        &NewText {
            resource_id: ids[0],
            derivative_id: None,
            kind: "page".into(),
            t0: None,
            page: Some(1),
            lang: None,
            text: "the quokka smiles".into(),
        },
    )?;
    // the newest deleted: its id must not come back
    st.with(|c| {
        c.execute("DELETE FROM resources WHERE id = ?", &[int(ids[2])])?;
        c.commit()
    })?;
    st.close()?;
    // one without the extension stays without it
    let plain = d.0.join("plain.db").to_string_lossy().into_owned();
    Store::new(&plain)?.open()?.close()?;

    let said = std::sync::Mutex::new(Vec::<String>::new());
    let log = |m: &str| {
        said.lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .push(m.to_string());
    };
    let out = fusion_catalogue::dbcare::salvage(&db, true, &log)?;
    let st = Store::new(&db)?.open()?;
    assert_eq!(
        schema::here(&st)?.version,
        crate::schema::SCHEMA.latest(),
        "{out:?}"
    );
    assert!(schema::here(&st)?.fts);
    assert_eq!(
        scalar(&st, "SELECT value FROM meta WHERE key = ?", &[s(KEY)])?,
        s(&crate::schema::SCHEMA.latest().to_string())
    );
    assert_eq!(scalar(&st, "SELECT COUNT(*) FROM resources", &[])?, int(3));
    assert_eq!(
        scalar(&st, "SELECT id FROM resources WHERE media_id = 3", &[])?,
        int(link)
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT title FROM resources WHERE id = ?",
            &[int(ids[0])]
        )?,
        s("Alpha")
    );
    assert_eq!(
        scalar(&st, "SELECT COUNT(*) FROM resource_facts", &[])?,
        int(1)
    );
    assert_eq!(
        scalar(
            &st,
            "SELECT COUNT(*) FROM resource_fts WHERE resource_fts MATCH 'quokka'",
            &[]
        )?,
        int(1)
    );
    assert_eq!(
        scalar(&st, "SELECT COUNT(*) FROM resources_all", &[])?,
        int(3)
    );
    // a new resource gets an id past the deleted one
    let (next, new) = model::add(&st, &{
        let mut r = model::NewResource::new(Kind::Document, Origin::Found);
        r.path = Some("/docs/d.pdf".into());
        r
    })?;
    assert!(new);
    let how = out
        .get_str("how")
        .map(pycompat::Py::to_str)
        .unwrap_or_default();
    if how == "row by row" {
        assert!(next > ids[2], "x{next} reuses an id (deleted x{})", ids[2]);
        let lines = said
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
            .clone();
        assert!(
            lines
                .iter()
                .any(|l| l.contains("fusion_resources: its tables made in the copy")),
            "{lines:?}"
        );
    }
    st.close()?;
    fusion_catalogue::dbcare::salvage(&plain, true, &|_| {})?;
    let p = Store::new(&plain)?.open()?;
    assert_eq!(super::extension_objects(&p)?, Vec::<String>::new());
    Ok(())
}
