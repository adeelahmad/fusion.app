//! Languages on every resource (ADR-121) and documents read like transcripts, on a copy of the HTTP fixture's
//! catalogue: the step that adds `translations` on a catalogue that has data (forward only, nothing lost), the
//! canonical language as a BCP-47 tag whatever label a source gave, the detector's facts and backfill, the counts and
//! filters, and the reader with the names the graph found marked where they are.

use fusion_config::Result;
use pycompat::Py;

use super::{answer, fail, get, int, list, ok, s};
use crate::language;
use crate::model::{self, Kind, NewResource, NewText, Origin, Source};
use crate::schema;

fn text(
    st: &fusion_catalogue::Store,
    rid: i64,
    kind: &str,
    page: Option<i64>,
    t: &str,
) -> Result<i64> {
    model::add_text(
        st,
        &NewText {
            resource_id: rid,
            derivative_id: None,
            kind: kind.into(),
            t0: None,
            page,
            lang: None,
            text: t.into(),
        },
    )
}

fn document(st: &fusion_catalogue::Store, name: &str) -> Result<i64> {
    let mut d = NewResource::new(Kind::Document, Origin::Found);
    d.path = Some(format!("/docs/{name}"));
    d.name = Some(name.into());
    d.mime = Some("application/pdf".into());
    Ok(model::add(st, &d)?.0)
}

fn column(st: &fusion_catalogue::Store, sql: &str, id: i64) -> Result<Py> {
    fusion_reads::db::scalar(st, sql, &[int(id)])
}

#[test]
fn the_step_comes_onto_a_catalogue_with_data_and_keeps_it() -> Result<()> {
    let h = super::fixture("lang-step")?;
    let st = h.store()?;
    let media = |st: &fusion_catalogue::Store| {
        fusion_reads::db::scalar(st, "SELECT COUNT(*) FROM media", &[])
    };
    let before = media(&st)?;
    // the catalogue as an older build left it (v6, a resource with a label for a language), then this build's steps
    schema::SCHEMA.upgrade(&st, 6)?;
    let mut old = NewResource::new(Kind::Document, Origin::Found);
    old.path = Some("/docs/old.pdf".into());
    let (rid, _) = model::add(&st, &old)?;
    st.with(|db| {
        // as an older build wrote a file's own label: the fact and the canonical column
        db.execute(
            "INSERT INTO resource_facts(resource_id, source, producer, data, at) VALUES (?, 'embedded', \
             'doc.meta@1', '{\"language\": \"English\"}', 1)",
            &[int(rid)],
        )?;
        db.execute("UPDATE resources SET language = 'English' WHERE id = ?", &[int(rid)])?;
        db.commit()
    })?;
    schema::SCHEMA.forget(&st);
    assert_eq!(schema::ensure(&st)?, schema::SCHEMA.latest());
    assert!(schema::here(&st)?.has(schema::LANGUAGE_STEP));
    assert_eq!(
        column(&st, "SELECT translations FROM resources WHERE id = ?", rid)?,
        Py::None
    );
    assert_eq!(media(&st)?, before);
    // the stored label is made a tag by the backfill
    let done = language::backfill(&st, 50)?;
    assert_eq!(get(&done, "tidied"), &int(1));
    assert_eq!(
        column(&st, "SELECT language FROM resources WHERE id = ?", rid)?,
        s("en")
    );
    Ok(())
}

#[test]
fn the_canonical_language_is_a_tag_and_translations_add_up() -> Result<()> {
    let h = super::fixture("lang-facts")?;
    let st = h.store()?;
    let rid = document(&st, "report.pdf")?;
    model::write_facts(
        &st,
        rid,
        Source::Embedded,
        "doc.meta@1",
        &super::json(r#"{"title": "Report", "language": "en_US"}"#)?,
        None,
    )?;
    model::write_facts(
        &st,
        rid,
        Source::Model,
        "text.translate@1",
        &super::json(r#"{"translations": ["urdu", "fr", "en-US", "nonsense words"]}"#)?,
        None,
    )?;
    model::write_facts(
        &st,
        rid,
        Source::User,
        "user",
        &super::json(r#"{"translations": "fr,pa"}"#)?,
        None,
    )?;
    assert_eq!(
        column(&st, "SELECT language FROM resources WHERE id = ?", rid)?,
        s("en-US")
    );
    assert_eq!(
        column(&st, "SELECT translations FROM resources WHERE id = ?", rid)?,
        s(r#"["fr","pa","ur"]"#)
    );
    let one = ok(
        &h.api,
        "GET /api/resources/{id}",
        &[("id", &format!("x{rid}"))],
        &[],
    )?;
    assert_eq!(get(&one, "language"), &s("en-US"));
    assert_eq!(get(&one, "language_name"), &s("English (United States)"));
    assert_eq!(list(&one, "translations").len(), 3);
    // a recording's language is its transcript's, as a tag
    let rec = ok(&h.api, "GET /api/resources/{id}", &[("id", "m1")], &[])?;
    assert_eq!(get(&rec, "language"), &s("ur-Latn"));
    assert_eq!(get(&rec, "language_name"), &s("Urdu (Latin script)"));
    Ok(())
}

#[test]
fn the_detector_finds_keeps_and_is_not_asked_twice() -> Result<()> {
    let h = super::fixture("lang-detect")?;
    let st = h.store()?;
    let fr = document(&st, "lettre.pdf")?;
    text(
        &st,
        fr,
        "page",
        Some(1),
        "Nous avons reçu votre lettre et nous vous remercions de votre patience pendant les travaux de la maison.",
    )?;
    let short = document(&st, "scan.pdf")?;
    text(&st, short, "ocr", Some(1), "p. 4")?;
    let none = document(&st, "empty.pdf")?;
    assert_eq!(language::stale(&st, 10)?, vec![fr, short]);
    let (status, done) = answer(
        &h.api,
        "POST /api/languages/detect",
        &[],
        &[],
        r#"{"limit": 10}"#,
    );
    assert_eq!(status, 200, "{done:?}");
    assert_eq!(
        (get(&done, "checked"), get(&done, "found")),
        (&int(2), &int(1))
    );
    assert_eq!(
        column(&st, "SELECT language FROM resources WHERE id = ?", fr)?,
        s("fr")
    );
    assert_eq!(
        column(&st, "SELECT language FROM resources WHERE id = ?", short)?,
        Py::None
    );
    assert_eq!(
        column(&st, "SELECT language FROM resources WHERE id = ?", none)?,
        Py::None
    );
    assert!(language::stale(&st, 10)?.is_empty());
    // what the file says wins over what Fusion found
    model::write_facts(
        &st,
        fr,
        Source::Embedded,
        "doc.meta@1",
        &super::json(r#"{"language": "de"}"#)?,
        None,
    )?;
    assert_eq!(
        column(&st, "SELECT language FROM resources WHERE id = ?", fr)?,
        s("de")
    );

    // the counts: the fixture's recordings (roman-urdu and english), the document
    let counts = ok(&h.api, "GET /api/languages", &[], &[])?;
    let row = |t: &str| {
        list(&counts, "languages")
            .iter()
            .find(|r| get(r, "tag") == &s(t))
            .cloned()
            .unwrap_or(Py::None)
    };
    assert_eq!(get(&row("ur-Latn"), "recordings"), &int(3));
    assert_eq!(get(&row("en"), "recordings"), &int(2));
    assert_eq!(get(&row("de"), "resources"), &int(1));
    assert_eq!(get(&row("de"), "name"), &s("German"));
    assert_eq!(get(&counts, "unknown"), &int(1));

    // the list by language: `ur` takes the Roman Urdu recordings, `de` the document, rubbish is a 400
    let ur = ok(&h.api, "GET /api/resources", &[], &[("language", "ur")])?;
    let refs: Vec<String> = list(&ur, "resources")
        .iter()
        .map(|r| get(r, "ref").to_str())
        .collect();
    assert_eq!(refs.len(), 3, "{refs:?}");
    assert!(refs.iter().all(|r| r.starts_with('m')));
    let de = ok(&h.api, "GET /api/resources", &[], &[("language", "de")])?;
    let refs: Vec<String> = list(&de, "resources")
        .iter()
        .map(|r| get(r, "ref").to_str())
        .collect();
    assert_eq!(refs, vec![format!("x{fr}")]);
    let (status, _) = answer(&h.api, "GET /api/resources", &[], &[("language", "!!")], "");
    assert_eq!(status, 400);
    // search by words, narrowed by language
    let hits = ok(
        &h.api,
        "GET /api/resources/search",
        &[],
        &[("q", "lettre"), ("language", "fr")],
    )?;
    assert_eq!(list(&hits, "hits").len(), 0);
    let hits = ok(
        &h.api,
        "GET /api/resources/search",
        &[],
        &[("q", "lettre"), ("language", "de")],
    )?;
    assert!(!list(&hits, "hits").is_empty());
    assert!(
        list(&hits, "hits")
            .iter()
            .all(|x| get(x, "ref") == &s(&format!("x{fr}")))
    );
    Ok(())
}

#[test]
fn a_document_reads_like_a_transcript_with_its_names_marked() -> Result<()> {
    let h = super::fixture("reader")?;
    let st = h.store()?;
    let rid = document(&st, "minutes.pdf")?;
    // a character outside the basic plane first: the marks count as the web page does (UTF-16)
    let first = text(
        &st,
        rid,
        "page",
        Some(1),
        "🙂 Minutes: Hina met Ali in Lahore about the new roof.",
    )?;
    text(
        &st,
        rid,
        "page",
        Some(2),
        "Sara will send the quote to Hina next week.",
    )?;
    assert_eq!(crate::reader::graph_stale(&st, 10)?, vec![rid]);
    let (status, done) = answer(&h.api, "POST /api/resources/names", &[], &[], "");
    assert_eq!(status, 200, "{done:?}");
    assert!(crate::reader::graph_stale(&st, 10)?.is_empty());
    let r = ok(
        &h.api,
        "GET /api/resources/{id}/reader",
        &[("id", &format!("x{rid}"))],
        &[],
    )?;
    let blocks = list(&r, "blocks");
    assert_eq!(blocks.len(), 2);
    assert_eq!(get(&blocks[0], "id"), &int(first));
    let marks = list(&blocks[0], "marks");
    let hina = marks
        .iter()
        .find(|m| get(m, "quote") == &s("Hina"))
        .ok_or_else(|| fail(format!("no Hina in {marks:?}")))?;
    let line: Vec<u16> = "🙂 Minutes: Hina met Ali in Lahore about the new roof."
        .encode_utf16()
        .collect();
    let (a, b) = (
        fusion_reads::db::i(get(hina, "a")).unwrap_or(0) as usize,
        fusion_reads::db::i(get(hina, "b")).unwrap_or(0) as usize,
    );
    assert_eq!(String::from_utf16_lossy(&line[a..b]), "Hina");
    // Hina is a named voice: a person, said twice, the most said name
    let names = list(&r, "names");
    assert_eq!(get(&names[0], "name"), &s("Hina"));
    assert_eq!(get(&names[0], "type"), &s("Person"));
    assert_eq!(get(&names[0], "said"), &int(2));
    // a recording isn't read here
    let (status, _) = answer(
        &h.api,
        "GET /api/resources/{id}/reader",
        &[("id", "m1")],
        &[],
        "",
    );
    assert_eq!(status, 404);
    // the graph keeps names only documents say when a recording's rebuild tidies
    let lahore =
        fusion_reads::db::scalar(&st, "SELECT id FROM kg_entities WHERE key = 'lahore'", &[])?;
    if let Some(id) = fusion_reads::db::i(&lahore) {
        fusion_reads::graph_build::tidy(&st, &[id].into_iter().collect())?;
        let still = fusion_reads::db::scalar(
            &st,
            "SELECT COUNT(*) FROM kg_entities WHERE id = ?",
            &[int(id)],
        )?;
        assert_eq!(still, int(1));
    }
    Ok(())
}

/// A picture's caption is Fusion's own words, in English: it says nothing of the picture's language, and one an
/// earlier build found from it is looked at again.
#[test]
fn a_caption_is_not_the_pictures_language() -> Result<()> {
    let h = super::fixture("lang-caption")?;
    let st = h.store()?;
    let urdu = document(&st, "notice.png")?;
    text(
        &st,
        urdu,
        "ocr",
        None,
        "باغ کی میٹنگ پیر کو صبح دس بجے ہوگی براہ کرم وقت پر آئیں شکریہ",
    )?;
    text(
        &st,
        urdu,
        "caption",
        None,
        "Arabic writing on a white background with a black and white picture of a garden and a gate",
    )?;
    let house = document(&st, "house.png")?;
    text(
        &st,
        house,
        "caption",
        None,
        "A cartoon house with a red roof and two windows",
    )?;
    for id in [urdu, house] {
        model::write_facts(
            &st,
            id,
            Source::Derived,
            "lang.detect@1",
            &super::json(r#"{"language": "en"}"#)?,
            None,
        )?;
    }
    assert_eq!(language::stale(&st, 10)?, vec![urdu, house]);
    language::backfill(&st, 10)?;
    let of = |id| column(&st, "SELECT language FROM resources WHERE id = ?", id);
    assert_eq!((of(urdu)?, of(house)?), (s("ur"), Py::None));
    assert!(language::stale(&st, 10)?.is_empty());
    Ok(())
}

/// One saved page can be a whole export: millions of characters in one text, mostly numbers. Its names are read in
/// pieces, each found where it is in the whole text, and what's past the first few million characters is left.
#[test]
fn a_very_long_page_is_read_for_names_too() -> Result<()> {
    let h = super::fixture("long-page")?;
    let st = h.store()?;
    let mut long = String::new();
    let rows = |long: &mut String, n: usize| {
        for k in 0..n {
            long.push_str(&format!(
                "é {k} 12:{:02} {}.50 14 March 2024;",
                k % 60,
                k * 7
            ));
            if k % 50 == 0 {
                long.push('\n');
            }
        }
    };
    rows(&mut long, 5000);
    long.push_str("\nMinutes: Sara met John in London about the new roof.\n");
    rows(&mut long, 5000);
    let rid = document(&st, "export.html")?;
    text(&st, rid, "body", None, &long)?;
    let ctx = fusion_reads::graph_build::context(&st, None)?;
    crate::reader::graph_one(&st, rid, &ctx)?;
    let sara = fusion_reads::db::one(
        &st,
        "SELECT a, b FROM kg_resource_evidence WHERE resource_id = ? AND quote = 'Sara'",
        &[int(rid)],
    )?
    .ok_or_else(|| fail("no Sara"))?;
    let at = |k: &str| fusion_reads::db::i(get(&Py::Dict(sara.clone()), k)).unwrap_or(0) as usize;
    let there: String = long.chars().skip(at("a")).take(at("b") - at("a")).collect();
    assert_eq!(there, "Sara");
    // past the most that's read
    let mut far = " ".repeat(4_000_000);
    far.push_str("\nThe roof is in London.");
    let rid = document(&st, "far.html")?;
    text(&st, rid, "body", None, "Sara was here.")?;
    text(&st, rid, "body", None, &far)?;
    crate::reader::graph_one(&st, rid, &ctx)?;
    let said = |q: &str| {
        column(
            &st,
            &format!(
                "SELECT COUNT(*) FROM kg_resource_evidence WHERE resource_id = ? AND quote = '{q}'"
            ),
            rid,
        )
    };
    assert_eq!((said("Sara")?, said("London")?), (int(1), int(0)));
    Ok(())
}
