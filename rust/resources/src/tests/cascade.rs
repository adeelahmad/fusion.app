//! Forgetting cascades: a recording forgotten (`DELETE FROM media`, as `POST /api/forget` does) takes its link row
//! and everything hanging from it; a collection deleted takes its resource members; a derivative its children.

use fusion_catalogue::Store;
use fusion_config::Result;
use pycompat::Py;

use super::{dir, int, s, scalar};
use crate::model::{self, Kind, NewDerivative, NewText, Source};
use crate::schema;

fn count(st: &Store, sql: &str, args: &[Py]) -> Result<i64> {
    Ok(fusion_reads::db::i(&scalar(st, sql, args)?).unwrap_or(-1))
}

fn found(st: &Store, word: &str) -> Result<i64> {
    count(
        st,
        "SELECT COUNT(*) FROM resource_fts WHERE resource_fts MATCH ?",
        &[s(word)],
    )
}

#[test]
fn forgetting_a_recording_takes_everything_hanging_from_it() -> Result<()> {
    let d = dir("cascade")?;
    let st = Store::new(&d.0.join("pytts.db").to_string_lossy())?.open()?;
    st.with(|db| {
        for (id, path) in [(1, "/r/one.mp4"), (2, "/r/two.wav")] {
            db.execute(
                "INSERT INTO media(id, path, name, has_video, first_seen, updated) VALUES (?, ?, ?, ?, 1, 1)",
                &[int(id), s(path), s(path.rsplit('/').next().unwrap_or(path)), int(i64::from(id == 1))],
            )?;
        }
        db.execute("INSERT INTO collections(id, name) VALUES (5, 'Five')", &[])?;
        db.commit()
    })?;
    let one = model::for_media(&st, 1)?;
    let two = model::for_media(&st, 2)?;
    assert_eq!(model::for_media(&st, 1)?, one, "the link is made once");
    assert_eq!(
        scalar(&st, "SELECT kind FROM resources WHERE id = ?", &[int(one)])?,
        s("video")
    );
    // what hangs from recording 1: facts, a frame and its OCR, text, a part with its own facts, the part in a
    // collection, a generation, graph evidence
    model::write_facts(
        &st,
        one,
        Source::Embedded,
        "video.probe@1",
        &super::json(r#"{"title": "One"}"#)?,
        None,
    )?;
    let frame = model::add_derivative(&st, &{
        let mut x = NewDerivative::new(one, "keyframe", "t=000001.000", "video.keyframes@1");
        x.t0 = Some(1.0);
        x
    })?;
    let ocr = model::add_derivative(&st, &{
        let mut x = NewDerivative::new(one, "ocr", "t=000001.000", "image.ocr@1");
        x.parent_id = Some(frame);
        x.data = Some(super::json(r#"{"blocks": [{"text": "zebra"}]}"#)?);
        x
    })?;
    let text = model::add_text(
        &st,
        &NewText {
            resource_id: one,
            derivative_id: Some(ocr),
            kind: "ocr".into(),
            t0: Some(1.0),
            page: None,
            lang: Some("en".into()),
            text: "a zebra crossing".into(),
        },
    )?;
    let part = model::add_part(&st, one, "att:1", Kind::Image, Some("still.jpg"))?;
    model::write_facts(
        &st,
        part,
        Source::Derived,
        "test@1",
        &super::json(r#"{"width": 640}"#)?,
        None,
    )?;
    model::add_text(
        &st,
        &NewText {
            resource_id: part,
            derivative_id: None,
            kind: "caption".into(),
            t0: None,
            page: None,
            lang: None,
            text: "a giraffe".into(),
        },
    )?;
    st.with(|db| {
        db.execute(
            "INSERT INTO collection_resources(collection_id, resource_id, how, at) VALUES (5, ?, 'added', 1)",
            &[int(part)],
        )?;
        db.execute(
            "INSERT INTO generations(resource_id, step, executor, created) VALUES (?, 'make.image@1', 'builtin:test', 1)",
            &[int(part)],
        )?;
        db.execute(
            "INSERT INTO kg_resource_evidence(resource_id, text_id, entity_key, origin, created) VALUES (?, ?, 'zebra', 'resource', 1)",
            &[int(one), int(text)],
        )?;
        db.execute(
            "INSERT INTO flow_memo(key, step, version, inputs, outputs, at) VALUES ('k1', 'video.keyframes', 1, '{}', '{}', 1)",
            &[],
        )?;
        db.commit()
    })?;
    // recording 2's own, which must stay
    model::write_facts(
        &st,
        two,
        Source::Fs,
        "scan",
        &super::json(r#"{"title": "Two"}"#)?,
        None,
    )?;
    model::add_text(
        &st,
        &NewText {
            resource_id: two,
            derivative_id: None,
            kind: "label".into(),
            t0: None,
            page: None,
            lang: None,
            text: "zebra two".into(),
        },
    )?;
    assert_eq!(found(&st, "zebra")?, 2);
    assert_eq!(found(&st, "giraffe")?, 1);
    // forgotten as the API forgets
    st.with(|db| {
        db.execute("DELETE FROM media WHERE id IN (?)", &[int(1)])?;
        db.commit()
    })?;
    for (table, column) in [
        ("resources", "id"),
        ("resource_facts", "resource_id"),
        ("derivatives", "resource_id"),
        ("resource_text", "resource_id"),
        ("collection_resources", "resource_id"),
        ("generations", "resource_id"),
        ("kg_resource_evidence", "resource_id"),
    ] {
        for rid in [one, part] {
            let n = count(
                &st,
                &format!("SELECT COUNT(*) FROM {table} WHERE {column} = ?"),
                &[int(rid)],
            )?;
            assert_eq!(n, 0, "{table} still has x{rid}");
        }
    }
    assert_eq!(count(&st, "SELECT COUNT(*) FROM derivatives", &[])?, 0);
    // the full-text index forgot the text too (its triggers fire on the cascade)
    assert_eq!(found(&st, "zebra")?, 1);
    assert_eq!(found(&st, "giraffe")?, 0);
    // recording 2 and its own stay; the memo stays (content-addressed, no owner)
    assert_eq!(
        count(
            &st,
            "SELECT COUNT(*) FROM resources WHERE media_id = 2",
            &[]
        )?,
        1
    );
    assert_eq!(
        count(
            &st,
            "SELECT COUNT(*) FROM resource_facts WHERE resource_id = ?",
            &[int(two)]
        )?,
        1
    );
    assert_eq!(count(&st, "SELECT COUNT(*) FROM flow_memo", &[])?, 1);
    assert_eq!(schema::here(&st)?.version, crate::schema::SCHEMA.latest());
    Ok(())
}

#[test]
fn a_collection_or_a_derivative_takes_what_hangs_from_it() -> Result<()> {
    let d = dir("cascade2")?;
    let st = Store::new(&d.0.join("pytts.db").to_string_lossy())?.open()?;
    st.with(|db| {
        db.execute("INSERT INTO collections(id, name) VALUES (5, 'Five')", &[])?;
        db.commit()
    })?;
    let (pic, _) = model::add(&st, &{
        let mut r = model::NewResource::new(Kind::Image, model::Origin::Found);
        r.path = Some("/p/a.jpg".into());
        r
    })?;
    st.with(|db| {
        db.execute(
            "INSERT INTO collection_resources(collection_id, resource_id, how, at) VALUES (5, ?, 'added', 1)",
            &[int(pic)],
        )?;
        db.commit()
    })?;
    let page = model::add_derivative(&st, &NewDerivative::new(pic, "thumb", "", "image.thumb@1"))?;
    let child = model::add_derivative(&st, &{
        let mut x = NewDerivative::new(pic, "ocr", "", "image.ocr@1");
        x.parent_id = Some(page);
        x
    })?;
    model::add_text(
        &st,
        &NewText {
            resource_id: pic,
            derivative_id: Some(child),
            kind: "ocr".into(),
            t0: None,
            page: None,
            lang: None,
            text: "okapi".into(),
        },
    )?;
    st.with(|db| {
        db.execute("DELETE FROM derivatives WHERE id = ?", &[int(page)])?;
        db.commit()
    })?;
    assert_eq!(
        count(
            &st,
            "SELECT COUNT(*) FROM derivatives WHERE resource_id = ?",
            &[int(pic)]
        )?,
        0
    );
    assert_eq!(count(&st, "SELECT COUNT(*) FROM resource_text", &[])?, 0);
    assert_eq!(found(&st, "okapi")?, 0);
    st.with(|db| {
        db.execute("DELETE FROM collections WHERE id = 5", &[])?;
        db.commit()
    })?;
    assert_eq!(
        count(&st, "SELECT COUNT(*) FROM collection_resources", &[])?,
        0
    );
    assert_eq!(count(&st, "SELECT COUNT(*) FROM resources", &[])?, 1);
    Ok(())
}

#[test]
fn a_file_added_before_it_is_transcribed_is_the_same_resource() -> Result<()> {
    let d = dir("adopted")?;
    let st = Store::new(&d.0.join("pytts.db").to_string_lossy())?.open()?;
    schema::ensure(&st)?;
    st.with(|db| {
        for (id, origin) in [(1, "found"), (2, "imported"), (3, "imported")] {
            let path = format!("/r/{id}.m4a");
            db.execute(
                "INSERT INTO resources(id, uid, kind, origin, path, first_seen, updated) VALUES (?, hex(randomblob(8)), 'audio', ?, ?, 1, 1)",
                &[int(id + 40), s(origin), s(&path)],
            )?;
            db.execute(
                "INSERT INTO media(id, path, name, has_video, first_seen, updated) VALUES (?, ?, ?, 0, 1, 1)",
                &[int(id), s(&path), s(&path[3..])],
            )?;
        }
        db.commit()
    })?;
    assert_eq!(model::for_media(&st, 1)?, 41);
    assert_eq!(
        model::for_media(&st, 2)?,
        42,
        "what was noted of an imported recording stays with it"
    );
    assert_eq!(model::for_media_many(&st, &[3])?, [(3, 43)]);
    Ok(())
}
