//! The `/api/resources…` routes on a copy of the HTTP fixture's catalogue (and of a transcribed one when
//! PYTTS_TEST_CATALOGUE names it), through `fusion_reads::api::handle` as the front door calls it: what they answer
//! before the extension exists (from `media`, creating nothing: the SQL console's table list after every GET is the
//! one after opening), then over resources, facts, derivatives, files, text, parts and collections.

use fusion_config::Result;
use fusion_reads::api::Reply;
use pycompat::Py;

use super::{answer, ask, extension_objects, fail, get, int, list, ok, s, tables};
use crate::derived::DerivedStore;
use crate::model::{self, Kind, NewDerivative, NewResource, NewText, Origin, Source};

/// Every GET route once, with what each takes.
fn every_get(h: &super::Home) -> Vec<(u16, Py)> {
    let api = &h.api;
    let mut out = Vec::new();
    for (route, params, query) in [
        ("GET /api/resources", vec![], vec![]),
        (
            "GET /api/resources",
            vec![],
            vec![("kind", "image,document"), ("parts", "1")],
        ),
        (
            "GET /api/resources",
            vec![],
            vec![("limit", "2"), ("after", "1716239400~m3")],
        ),
        ("GET /api/resources/kinds", vec![], vec![]),
        ("GET /api/resources/search", vec![], vec![("q", "budget")]),
        ("GET /api/resources/{id}", vec![("id", "m1")], vec![]),
        ("GET /api/resources/{id}", vec![("id", "x1")], vec![]),
        (
            "GET /api/resources/{id}/derivatives",
            vec![("id", "m1")],
            vec![],
        ),
        (
            "GET /api/resources/{id}/derivatives/{did}/file",
            vec![("id", "m1"), ("did", "1")],
            vec![],
        ),
        ("GET /api/resources/{id}/parts", vec![("id", "m1")], vec![]),
        (
            "GET /api/resources/collections/{id}",
            vec![("id", "1")],
            vec![],
        ),
    ] {
        out.push(answer(api, route, &params, &query, ""));
    }
    out
}

/// A collection of the test's own (the fixture has none).
fn collection(st: &fusion_catalogue::Store, id: i64, name: &str) -> Result<()> {
    st.with(|db| {
        db.execute(
            "INSERT INTO collections(id, name, created, updated) VALUES (?, ?, 1, 1)",
            &[int(id), s(name)],
        )?;
        db.commit()
    })
}

fn refs(page: &Py) -> Vec<String> {
    list(page, "resources")
        .iter()
        .map(|r| get(r, "ref").to_str())
        .collect()
}

#[test]
fn before_the_extension_recordings_are_resources_and_nothing_is_made() -> Result<()> {
    let h = super::fixture("api-before")?;
    let st = h.store()?;
    collection(&st, 1, "Roof")?;
    let opened = tables(&h.db())?;
    assert_eq!(extension_objects(&st)?, Vec::<String>::new());
    let answers = every_get(&h);
    assert_eq!(tables(&h.db())?, opened, "a GET made a table");
    assert_eq!(extension_objects(&st)?, Vec::<String>::new());
    let statuses: Vec<u16> = answers.iter().map(|(status, _)| *status).collect();
    assert_eq!(
        statuses,
        vec![200, 200, 200, 200, 200, 200, 404, 200, 404, 200, 200],
        "{answers:?}"
    );
    // the list: the six recordings, newest first
    let page = &answers[0].1;
    assert_eq!(refs(page), vec!["m6", "m4", "m3", "m2", "m1", "m5"]);
    let first = &list(page, "resources")[0];
    assert_eq!(get(first, "kind"), &s("audio"));
    assert_eq!(get(first, "origin"), &s("found"));
    assert_eq!(get(first, "resource_id"), &Py::None);
    assert_eq!(get(first, "media_id"), &int(6));
    assert_eq!(get(first, "dated"), &Py::Float(1719832500.0));
    assert_eq!(get(page, "next"), &Py::None);
    // pictures and documents: none yet, and the recordings not even read
    assert_eq!(refs(&answers[1].1), Vec::<String>::new());
    // after m3: the next two
    assert_eq!(refs(&answers[2].1), vec!["m2", "m1"]);
    assert_eq!(get(&answers[2].1, "next"), &s("1709407800~m1"));
    // kinds: six audio, the extension not there
    let kinds = &answers[3].1;
    assert_eq!(get(&list(kinds, "kinds")[0], "count"), &int(6));
    assert_eq!(get(get(kinds, "extension"), "version"), &int(0));
    assert_eq!(
        get(get(kinds, "extension"), "latest"),
        &int(crate::schema::SCHEMA.latest())
    );
    // search: nothing (transcripts are /api/search's)
    assert_eq!(list(&answers[4].1, "hits").len(), 0);
    assert_eq!(get(&answers[4].1, "fts"), &Py::Bool(false));
    // a recording: its own facts, no link yet
    let one = &answers[5].1;
    assert_eq!(get(one, "ref"), &s("m1"));
    assert_eq!(get(one, "name"), &s("2024-03-02 Launch planning.wav"));
    assert_eq!(get(one, "has_video"), &Py::Bool(false));
    assert_eq!(list(one, "facts").len(), 0);
    assert_eq!(get(&answers[6].1, "error"), &s("no such resource"));
    assert_eq!(get(&answers[7].1, "total"), &int(0));
    assert_eq!(get(&answers[10].1, "resources"), &Py::List(vec![]));
    Ok(())
}

#[test]
fn paging_the_list_meets_every_row_once() -> Result<()> {
    let h = super::fixture("api-pages")?;
    let st = h.store()?;
    // undated resources and one dated the same moment as a recording
    for (name, dated) in [
        ("a.jpg", Some(1716239400.0)),
        ("b.jpg", None),
        ("c.jpg", None),
        ("d.jpg", Some(1.0)),
    ] {
        let mut r = NewResource::new(Kind::Image, Origin::Found);
        r.path = Some(format!("/p/{name}"));
        let (id, _) = model::add(&st, &r)?;
        if let Some(d) = dated {
            let mut facts = pycompat::Dict::new();
            facts.insert(s("dated"), Py::Float(d));
            model::write_facts(
                &st,
                id,
                Source::Embedded,
                "image.meta@1",
                &Py::Dict(facts),
                None,
            )?;
        }
    }
    st.with(|db| {
        db.execute("UPDATE media SET dated = NULL WHERE id = 5", &[])?;
        db.commit()
    })?;
    let whole = refs(&ok(&h.api, "GET /api/resources", &[], &[("limit", "500")])?);
    assert_eq!(
        whole,
        vec!["m6", "m4", "m3", "x1", "m2", "m1", "x4", "m5", "x3", "x2"]
    );
    for size in 1..=4 {
        let mut seen = Vec::new();
        let mut after: Option<String> = None;
        for _ in 0..20 {
            let size_text = size.to_string();
            let mut q = vec![("limit", size_text.as_str())];
            if let Some(a) = after.as_deref() {
                q.push(("after", a));
            }
            let page = ok(&h.api, "GET /api/resources", &[], &q)?;
            seen.extend(refs(&page));
            match get(&page, "next") {
                Py::Str(n) => after = Some(n.clone()),
                _ => break,
            }
        }
        assert_eq!(seen, whole, "pages of {size}");
    }
    // only pictures; only what was made (none)
    assert_eq!(
        refs(&ok(
            &h.api,
            "GET /api/resources",
            &[],
            &[("kind", "image")]
        )?),
        vec!["x1", "x4", "x3", "x2"]
    );
    assert_eq!(
        refs(&ok(
            &h.api,
            "GET /api/resources",
            &[],
            &[("origin", "made")]
        )?),
        Vec::<String>::new()
    );
    // what the list refuses
    for q in [
        ("kind", "photo"),
        ("origin", "stolen"),
        ("after", "yesterday"),
        ("after", "1~r3"),
        ("limit", "ten"),
    ] {
        let (status, body) = answer(&h.api, "GET /api/resources", &[], &[q], "");
        assert_eq!(status, 400, "{q:?}: {body:?}");
    }
    Ok(())
}

#[test]
fn resources_their_facts_derivatives_files_text_and_parts() -> Result<()> {
    let h = super::fixture("api-after")?;
    let st = h.store()?;
    let api = &h.api;
    // recording 2 gets its link; a picture with facts, a thumbnail in the derived store, OCR text; a mailbox with
    // a message
    let link = model::for_media(&st, 2)?;
    let mut pic = NewResource::new(Kind::Image, Origin::Found);
    pic.path = Some("/photos/2024/IMG_0001.jpg".into());
    pic.name = Some("IMG_0001.jpg".into());
    pic.mime = Some("image/jpeg".into());
    let (pid, _) = model::add(&st, &pic)?;
    model::write_facts(
        &st,
        pid,
        Source::Embedded,
        "image.meta@1",
        &super::json(
            r#"{"title": "Budget whiteboard", "dated": 1714000000.0, "width": 4000, "height": 3000}"#,
        )?,
        None,
    )?;
    let store = DerivedStore::for_home(&h.home(), &api.env);
    let memo = super::store::key(7)?;
    let put = store.put(&memo, "thumb.jpg", b"\xff\xd8\xffthumb")?;
    let mut thumb = NewDerivative::new(pid, "thumb", "", "image.thumb@1");
    thumb.mime = Some("image/jpeg".into());
    thumb.file = Some(put.file.clone());
    thumb.size = Some(put.size as i64);
    thumb.digest = Some(put.digest.clone());
    thumb.memo = Some(memo.as_str().to_string());
    thumb.boxed = Some(super::json("[0, 0, 1, 1]")?);
    let tid = model::add_derivative(&st, &thumb)?;
    let mut ocr = NewDerivative::new(pid, "ocr", "", "image.ocr@1");
    ocr.data = Some(super::json(r#"{"blocks": [{"text": "Q3 budget: 1.2M"}]}"#)?);
    let oid = model::add_derivative(&st, &ocr)?;
    model::add_text(
        &st,
        &NewText {
            resource_id: pid,
            derivative_id: Some(oid),
            kind: "ocr".into(),
            t0: None,
            page: None,
            lang: Some("en".into()),
            text: "Q3 budget: 1.2M for the new roof".into(),
        },
    )?;
    let mut mbox = NewResource::new(Kind::Mailbox, Origin::Imported);
    mbox.path = Some("/mail/2023.mbox".into());
    mbox.name = Some("2023.mbox".into());
    let (mid, _) = model::add(&st, &mbox)?;
    let msg = model::add_part(&st, mid, "msg:1@0+5120", Kind::Email, Some("Roof quote"))?;
    model::write_facts(
        &st,
        msg,
        Source::Embedded,
        "email.parse@1",
        &super::json(r#"{"title": "Roof quote", "author": "Builder"}"#)?,
        None,
    )?;
    // a frame of recording 2's text: found by search under the recording's own name
    model::add_text(
        &st,
        &NewText {
            resource_id: link,
            derivative_id: None,
            kind: "label".into(),
            t0: Some(3.0),
            page: None,
            lang: None,
            text: "roof budget slide".into(),
        },
    )?;

    // the list: the picture among the recordings by its date, the mailbox (undated) last, the message not at the top
    let page = ok(api, "GET /api/resources", &[], &[])?;
    let (xp, xm) = (format!("x{pid}"), format!("x{mid}"));
    assert_eq!(
        refs(&page),
        vec!["m6", "m4", "m3", &xp, "m2", "m1", "m5", &xm]
    );
    let m2 = list(&page, "resources")
        .iter()
        .find(|r| get(r, "ref") == &s("m2"))
        .ok_or_else(|| fail("no m2"))?;
    assert_eq!(get(m2, "resource_id"), &int(link));
    assert_eq!(get(m2, "uid").to_str().len(), 16);
    let with_parts = refs(&ok(
        api,
        "GET /api/resources",
        &[],
        &[("parts", "1"), ("kind", "email")],
    )?);
    assert_eq!(with_parts, vec![format!("x{msg}")]);
    // kinds
    let kinds = ok(api, "GET /api/resources/kinds", &[], &[])?;
    let count = |k: &str| {
        list(&kinds, "kinds")
            .iter()
            .find(|x| get(x, "kind") == &s(k))
            .map(|x| get(x, "count").clone())
    };
    assert_eq!(count("audio"), Some(int(6)));
    assert_eq!(count("image"), Some(int(1)));
    assert_eq!(count("mailbox"), Some(int(1)));
    assert_eq!(count("email"), Some(int(0)));
    assert_eq!(get(&kinds, "parts"), &int(1));
    assert_eq!(
        get(get(&kinds, "extension"), "version"),
        &int(crate::schema::SCHEMA.latest())
    );
    assert_eq!(get(get(&kinds, "extension"), "fts"), &Py::Bool(true));
    // one resource: canonical columns from its facts, what's derived, text, collections
    let one = ok(
        api,
        "GET /api/resources/{id}",
        &[("id", &format!("x{pid}"))],
        &[],
    )?;
    assert_eq!(get(&one, "title"), &s("Budget whiteboard"));
    assert_eq!(get(&one, "width"), &int(4000));
    assert_eq!(get(&one, "mime"), &s("image/jpeg"));
    assert_eq!(list(&one, "facts").len(), 1);
    assert_eq!(get(get(&one, "derivatives"), "thumb"), &int(1));
    assert_eq!(get(get(&one, "derivatives"), "ocr"), &int(1));
    assert_eq!(get(&one, "texts"), &int(1));
    let same = ok(
        api,
        "GET /api/resources/{id}",
        &[("id", &pid.to_string())],
        &[],
    )?;
    assert_eq!(get(&same, "ref"), get(&one, "ref"));
    // a linked recording by either name: the recording's ref
    let by_link = ok(
        api,
        "GET /api/resources/{id}",
        &[("id", &format!("x{link}"))],
        &[],
    )?;
    assert_eq!(get(&by_link, "ref"), &s("m2"));
    assert_eq!(get(&by_link, "texts"), &int(1));
    // derivatives: by kind, data and box read back, a file's url
    let ds = ok(
        api,
        "GET /api/resources/{id}/derivatives",
        &[("id", &format!("x{pid}"))],
        &[],
    )?;
    assert_eq!(get(&ds, "total"), &int(2));
    let kinds_seen: Vec<String> = list(&ds, "derivatives")
        .iter()
        .map(|x| get(x, "kind").to_str())
        .collect();
    assert_eq!(kinds_seen, vec!["ocr", "thumb"]);
    let ocr_row = &list(&ds, "derivatives")[0];
    assert!(matches!(get(ocr_row, "data"), Py::Dict(_)), "{ocr_row:?}");
    assert_eq!(get(ocr_row, "url"), &Py::None);
    let thumb_row = &list(&ds, "derivatives")[1];
    assert_eq!(get(thumb_row, "box"), &super::json("[0, 0, 1, 1]")?);
    assert_eq!(
        get(thumb_row, "url"),
        &s(&format!("/api/resources/x{pid}/derivatives/{tid}/file"))
    );
    let only = ok(
        api,
        "GET /api/resources/{id}/derivatives",
        &[("id", &format!("x{pid}"))],
        &[("kind", "thumb")],
    )?;
    assert_eq!(get(&only, "total"), &int(1));
    // the file: from the derived store, its type the row's
    match ask(
        api,
        "GET /api/resources/{id}/derivatives/{did}/file",
        &[("id", &format!("x{pid}")), ("did", &tid.to_string())],
        &[],
        "",
    )? {
        Reply::File { path, headers } => {
            assert_eq!(path, put.path);
            assert_eq!(
                headers,
                vec![("Content-Type".to_string(), "image/jpeg".to_string())]
            );
        }
        other => return Err(fail(format!("not a file: {other:?}"))),
    }
    let inline = answer(
        api,
        "GET /api/resources/{id}/derivatives/{did}/file",
        &[("id", &format!("x{pid}")), ("did", &oid.to_string())],
        &[],
        "",
    );
    assert_eq!(inline.0, 404);
    let elsewhere = answer(
        api,
        "GET /api/resources/{id}/derivatives/{did}/file",
        &[("id", "m2"), ("did", &tid.to_string())],
        &[],
        "",
    );
    assert_eq!(elsewhere.0, 404);
    // a row that would point outside the store is refused
    st.with(|db| {
        db.execute(
            "UPDATE derivatives SET file = '../../config.yml' WHERE id = ?",
            &[int(tid)],
        )?;
        db.commit()
    })?;
    let steered = answer(
        api,
        "GET /api/resources/{id}/derivatives/{did}/file",
        &[("id", &format!("x{pid}")), ("did", &tid.to_string())],
        &[],
        "",
    );
    assert_eq!(steered.0, 400, "{steered:?}");
    // parts
    let parts = ok(
        api,
        "GET /api/resources/{id}/parts",
        &[("id", &format!("x{mid}"))],
        &[],
    )?;
    assert_eq!(get(&parts, "total"), &int(1));
    assert_eq!(get(&list(&parts, "parts")[0], "title"), &s("Roof quote"));
    assert_eq!(get(&list(&parts, "parts")[0], "part"), &s("msg:1@0+5120"));
    // search: OCR text through the index (the recording's text under its own name), then names
    let hits = ok(api, "GET /api/resources/search", &[], &[("q", "roof")])?;
    assert_eq!(get(&hits, "fts"), &Py::Bool(true));
    let found: Vec<(String, String)> = list(&hits, "hits")
        .iter()
        .map(|x| (get(x, "ref").to_str(), get(x, "match").to_str()))
        .collect();
    assert!(
        found.contains(&(format!("x{pid}"), "text".into())),
        "{found:?}"
    );
    assert!(found.contains(&("m2".into(), "text".into())), "{found:?}");
    assert!(
        found.contains(&(format!("x{msg}"), "name".into())),
        "{found:?}"
    );
    let m2hit = list(&hits, "hits")
        .iter()
        .find(|x| get(x, "ref") == &s("m2"))
        .ok_or_else(|| fail("no m2 hit"))?;
    assert_eq!(get(m2hit, "name"), &s("2024-04-15 Budget meeting.wav"));
    assert!(
        get(m2hit, "snippet").to_str().contains("[roof]"),
        "{m2hit:?}"
    );
    let pictures = ok(
        api,
        "GET /api/resources/search",
        &[],
        &[("q", "roof"), ("kind", "image")],
    )?;
    assert_eq!(list(&pictures, "hits").len(), 1);
    assert_eq!(
        answer(api, "GET /api/resources/search", &[], &[("q", " ")], "").0,
        400
    );
    assert_eq!(
        answer(
            api,
            "GET /api/resources/search",
            &[],
            &[("q", "\"unclosed")],
            ""
        )
        .0,
        400
    );
    // without the full-text index: the words as they are
    st.with(|db| {
        db.execute(
            "INSERT INTO meta(key, value) VALUES ('fusion_resources_fts', 'off')",
            &[],
        )?;
        db.commit()
    })?;
    let plain = ok(api, "GET /api/resources/search", &[], &[("q", "1.2M")])?;
    assert_eq!(get(&plain, "fts"), &Py::Bool(false));
    assert_eq!(list(&plain, "hits").len(), 1);
    // what the routes refuse
    for (route, id, status) in [
        ("GET /api/resources/{id}", "zz", 400),
        ("GET /api/resources/{id}", "x999", 404),
        ("GET /api/resources/{id}", "m999", 404),
        ("GET /api/resources/{id}/parts", "y1", 400),
        ("GET /api/resources/{id}/derivatives", "x999", 404),
    ] {
        assert_eq!(
            answer(api, route, &[("id", id)], &[], "").0,
            status,
            "{route} {id}"
        );
    }
    Ok(())
}

#[test]
fn collections_take_resources_and_recordings_apart() -> Result<()> {
    let h = super::fixture("api-collect")?;
    let st = h.store()?;
    let api = &h.api;
    collection(&st, 1, "Roof")?;
    let mut doc = NewResource::new(Kind::Document, Origin::Found);
    doc.path = Some("/docs/roof.pdf".into());
    let (did, _) = model::add(&st, &doc)?;
    let before_items = super::scalar(
        &st,
        "SELECT COUNT(*) FROM collection_items WHERE collection_id = 1",
        &[],
    )?;
    let body = format!(r#"{{"collection": 1, "resources": ["x{did}", "m5"]}}"#);
    let (status, out) = answer(api, "POST /api/resources/collect", &[], &[], &body);
    assert_eq!(status, 200, "{out:?}");
    assert_eq!(get(get(&out, "resources"), "added"), &int(1));
    assert_eq!(get(get(&out, "recordings"), "added"), &int(1));
    assert!(matches!(get(&out, "collection"), Py::Dict(_)));
    // the recording went through the collection's own items, the document into collection_resources
    let items = super::scalar(
        &st,
        "SELECT COUNT(*) FROM collection_items WHERE collection_id = 1",
        &[],
    )?;
    assert_ne!(items, before_items);
    let members = ok(
        api,
        "GET /api/resources/collections/{id}",
        &[("id", "1")],
        &[],
    )?;
    assert_eq!(get(&members, "total"), &int(1));
    assert_eq!(
        get(&list(&members, "resources")[0], "ref"),
        &s(&format!("x{did}"))
    );
    assert_eq!(get(&list(&members, "resources")[0], "how"), &s("added"));
    let one = ok(
        api,
        "GET /api/resources/{id}",
        &[("id", &format!("x{did}"))],
        &[],
    )?;
    assert_eq!(get(&one, "collections"), &Py::List(vec![int(1)]));
    // excluded, then let back in, then removed
    let ex = format!(r#"{{"collection": "1", "action": "exclude", "resources": [{did}]}}"#);
    assert_eq!(
        answer(api, "POST /api/resources/collect", &[], &[], &ex).0,
        200
    );
    assert_eq!(
        get(
            &ok(
                api,
                "GET /api/resources/collections/{id}",
                &[("id", "1")],
                &[]
            )?,
            "total"
        ),
        &int(0)
    );
    let shut = ok(
        api,
        "GET /api/resources/collections/{id}",
        &[("id", "1")],
        &[("excluded", "1")],
    )?;
    assert_eq!(get(&shut, "total"), &int(1));
    let back = format!(r#"{{"collection": 1, "action": "include", "resources": ["x{did}"]}}"#);
    assert_eq!(
        answer(api, "POST /api/resources/collect", &[], &[], &back).0,
        200
    );
    let add = format!(r#"{{"collection": 1, "resources": ["x{did}"]}}"#);
    assert_eq!(
        answer(api, "POST /api/resources/collect", &[], &[], &add).0,
        200
    );
    let rm = format!(r#"{{"collection": 1, "action": "remove", "resources": ["x{did}"]}}"#);
    assert_eq!(
        answer(api, "POST /api/resources/collect", &[], &[], &rm).0,
        200
    );
    assert_eq!(
        super::scalar(&st, "SELECT COUNT(*) FROM collection_resources", &[])?,
        int(0)
    );
    // what it refuses
    for (b, status) in [
        (r#"{"resources": ["m1"]}"#.to_string(), 400),
        (r#"{"collection": 1, "resources": []}"#.to_string(), 400),
        (
            r#"{"collection": 1, "action": "steal", "resources": ["m1"]}"#.to_string(),
            400,
        ),
        (
            r#"{"collection": 999, "resources": ["m1"]}"#.to_string(),
            404,
        ),
        (
            r#"{"collection": 1, "resources": ["x999"]}"#.to_string(),
            404,
        ),
        (
            r#"{"collection": 1, "resources": ["nope"]}"#.to_string(),
            400,
        ),
        ("not json".to_string(), 400),
    ] {
        assert_eq!(
            answer(api, "POST /api/resources/collect", &[], &[], &b).0,
            status,
            "{b}"
        );
    }
    assert_eq!(
        answer(
            api,
            "GET /api/resources/collections/{id}",
            &[("id", "999")],
            &[],
            ""
        )
        .0,
        404
    );
    Ok(())
}

/// The same on a transcribed catalogue: GETs make nothing, the recordings are listed and counted.
#[test]
fn a_transcribed_catalogue_reads_the_same() -> Result<()> {
    let Some(h) = super::transcribed("api-full")? else {
        return Ok(());
    };
    let st = h.store()?;
    let opened = tables(&h.db())?;
    let page = ok(&h.api, "GET /api/resources", &[], &[("limit", "3")])?;
    let kinds = ok(&h.api, "GET /api/resources/kinds", &[], &[])?;
    let first = list(&page, "resources")
        .first()
        .cloned()
        .ok_or_else(|| fail("no resources"))?;
    let one = ok(
        &h.api,
        "GET /api/resources/{id}",
        &[("id", &get(&first, "ref").to_str())],
        &[],
    )?;
    ok(&h.api, "GET /api/resources/search", &[], &[("q", "the")])?;
    assert_eq!(tables(&h.db())?, opened);
    assert_eq!(extension_objects(&st)?, Vec::<String>::new());
    let media =
        fusion_reads::db::i(&super::scalar(&st, "SELECT COUNT(*) FROM media", &[])?).unwrap_or(0);
    let counted: i64 = list(&kinds, "kinds")
        .iter()
        .filter_map(|k| fusion_reads::db::i(get(k, "count")))
        .sum();
    assert_eq!(counted, media);
    assert_eq!(get(&one, "media_id"), get(&first, "media_id"));
    // a link made: the same recording, now with its resource id
    let mid = fusion_reads::db::i(get(&first, "media_id")).ok_or_else(|| fail("no media id"))?;
    let rid = model::for_media(&st, mid)?;
    let again = ok(&h.api, "GET /api/resources", &[], &[("limit", "3")])?;
    assert_eq!(get(&list(&again, "resources")[0], "resource_id"), &int(rid));
    assert_eq!(refs(&again), refs(&page));
    Ok(())
}

/// A video's keyframes with who was speaking when each was on screen (P11, SC), and a person's frames across
/// recordings; a voice renamed shows at once (read from the transcript, not stored on the frame).
#[test]
fn frames_carry_who_was_speaking() -> Result<()> {
    let h = super::fixture("api-frames")?;
    let st = h.store()?;
    let api = &h.api;
    let link = model::for_media(&st, 2)?;
    // recording 2: S1 (Ali) speaks 0-2 and 6.38-10.38, S2 (Unknown 1) 2.76-5.76; nobody at 2.5
    for (t, key) in [
        (1.0, "t=000001.000"),
        (2.5, "t=000002.500"),
        (4.0, "t=000004.000"),
        (7.0, "t=000007.000"),
    ] {
        let mut d = NewDerivative::new(link, "keyframe", key, "video.keyframes@1");
        d.t0 = Some(t);
        d.mime = Some("image/jpeg".into());
        d.file = Some(format!("ab/abc/{key}.jpg"));
        let id = model::add_derivative(&st, &d)?;
        // the first frame's text, read by image.ocr under it
        if key == "t=000001.000" {
            let mut o = NewDerivative::new(link, "ocr", key, "image.ocr@1");
            o.t0 = Some(t);
            o.parent_id = Some(id);
            let oid = model::add_derivative(&st, &o)?;
            model::add_text(
                &st,
                &NewText {
                    resource_id: link,
                    derivative_id: Some(oid),
                    kind: "ocr".into(),
                    t0: Some(t),
                    page: None,
                    lang: None,
                    text: "Q3 budget\nRoof quote".into(),
                },
            )?;
        }
    }
    model::add_derivative(
        &st,
        &NewDerivative::new(link, "thumb", "", "video.thumbnail@1"),
    )?;

    let page = ok(api, "GET /api/resources/{id}/frames", &[("id", "m2")], &[])?;
    assert_eq!(get(&page, "total"), &int(4), "keyframes only");
    let frames = list(&page, "frames");
    let who: Vec<String> = frames.iter().map(|f| get(f, "person").to_str()).collect();
    assert_eq!(who, ["Ali", "None", "Unknown 1", "Ali"]);
    let speakers: Vec<String> = frames.iter().map(|f| get(f, "speaker").to_str()).collect();
    assert_eq!(speakers, ["S1", "None", "S2", "S1"]);
    let text: Vec<String> = frames.iter().map(|f| get(f, "text").to_str()).collect();
    assert_eq!(text, ["Q3 budget\nRoof quote", "None", "None", "None"]);
    assert!(
        get(&frames[0], "line")
            .to_str()
            .starts_with("let's go through the budg")
    );
    assert!(
        get(&frames[0], "url")
            .to_str()
            .starts_with("/api/resources/m2/derivatives/")
    );
    // by its resource id too; paged
    let page = ok(
        api,
        "GET /api/resources/{id}/frames",
        &[("id", &format!("x{link}"))],
        &[("offset", "1"), ("limit", "2")],
    )?;
    let t: Vec<String> = list(&page, "frames")
        .iter()
        .map(|f| get(f, "t0").to_str())
        .collect();
    assert_eq!(t, ["2.5", "4.0"]);

    // what was on screen while Ali spoke, newest recording first
    let page = ok(api, "GET /api/resources/frames", &[], &[("person", "ali")])?;
    assert_eq!(get(&page, "person"), &s("Ali"));
    let keys: Vec<String> = list(&page, "frames")
        .iter()
        .map(|f| get(f, "key").to_str())
        .collect();
    assert_eq!(keys, ["t=000001.000", "t=000007.000"]);
    assert_eq!(get(&list(&page, "frames")[0], "recording"), &s("m2"));

    // a voice renamed: every frame says the new name
    fusion_reads::db::exec(
        &st,
        "UPDATE voices SET name = 'Ali Khan' WHERE name = 'Ali'",
        &[],
    )?;
    fusion_reads::db::commit(&st)?;
    let page = ok(api, "GET /api/resources/{id}/frames", &[("id", "m2")], &[])?;
    assert_eq!(get(&list(&page, "frames")[0], "person"), &s("Ali Khan"));

    let (status, _) = super::answer(
        api,
        "GET /api/resources/frames",
        &[],
        &[("person", "Nobody")],
        "",
    );
    assert_eq!(status, 404);
    let (status, _) = super::answer(api, "GET /api/resources/frames", &[], &[], "");
    assert_eq!(status, 400);
    Ok(())
}

#[test]
fn a_copy_made_from_a_file_can_be_deleted_and_nothing_else() -> Result<()> {
    let h = super::fixture("api-copies")?;
    let st = h.store()?;
    let rid = model::for_media(&st, 2)?;
    let store = DerivedStore::for_home(&h.home(), &h.api.env);
    let memo = super::store::key(9)?;
    let mut ids = Vec::new();
    for (kind, name) in [
        ("subtitled", "subtitled.mp4"),
        ("subtitles", "subtitles.srt"),
        ("keyframe", "f.jpg"),
    ] {
        let put = store.put(&memo, name, b"bytes")?;
        let mut d = NewDerivative::new(rid, kind, "", "test@1");
        d.file = Some(put.file.clone());
        d.memo = Some(memo.as_str().to_string());
        ids.push((model::add_derivative(&st, &d)?, put.path));
    }
    let made = ok(
        &h.api,
        "GET /api/resources/{id}/derivatives",
        &[("id", "m2")],
        &[("kind", "subtitled, subtitles,part")],
    )?;
    assert_eq!(get(&made, "total"), &int(2));
    let delete = |r: &str, id: i64| {
        answer(
            &h.api,
            "DELETE /api/resources/{id}/derivatives/{did}",
            &[("id", r), ("did", &id.to_string())],
            &[],
            "",
        )
    };
    assert_eq!(delete("m2", ids[2].0).0, 400, "a keyframe isn't a copy");
    assert_eq!(delete("m1", ids[0].0).0, 404, "another file's");
    assert!(ids.iter().all(|(_, p)| p.is_file()));
    let on_disk: u64 = ids[..2]
        .iter()
        .filter_map(|(_, p)| p.metadata().ok())
        .map(|m| m.len())
        .sum();
    let (status, said) = delete("m2", ids[0].0);
    assert_eq!(
        (status, get(&said, "bytes")),
        (200, &int(on_disk as i64)),
        "{said:?}"
    );
    // its subtitle file went with it; the keyframe beside them stays
    assert!(!ids[0].1.exists() && !ids[1].1.exists() && ids[2].1.is_file());
    assert_eq!(delete("m2", ids[0].0).0, 404);
    // it's committed: another connection sees it and can write (an open transaction held up every run)
    let other = h.store()?;
    let left = fusion_reads::db::one(
        &other,
        "SELECT COUNT(*) AS n FROM derivatives WHERE id = ?",
        &[int(ids[0].0)],
    )?;
    assert_eq!(
        left.map(|r| fusion_reads::db::at(&r, "n").clone()),
        Some(int(0))
    );
    let mut again = NewDerivative::new(rid, "part", "", "test@1");
    again.data = Some(Py::Dict(pycompat::Dict::new()));
    model::add_derivative(&other, &again)?;
    Ok(())
}
