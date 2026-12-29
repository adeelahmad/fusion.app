//! Highlights on a PDF and their comments (ADR-177): the step on a catalogue with data, what's kept and answered, what's
//! refused, comments found by search, and nothing left behind when a highlight or the file goes.

use fusion_config::Result;
use pycompat::{Dict, Py};

use super::{int, s};
use crate::highlights as H;
use crate::model::{self, Kind, NewResource, Origin, Ref};
use crate::schema;

fn file(st: &fusion_catalogue::Store, name: &str, mime: &str) -> Result<i64> {
    let mut d = NewResource::new(Kind::Document, Origin::Found);
    d.path = Some(format!("/docs/{name}"));
    d.name = Some(name.into());
    d.mime = Some(mime.into());
    Ok(model::add(st, &d)?.0)
}

fn sent(json: &str) -> Dict {
    match pycompat::json_loads(json) {
        Ok(Py::Dict(d)) => d,
        _ => Dict::new(),
    }
}

fn of(p: &Py, k: &str) -> Py {
    match p {
        Py::Dict(d) => fusion_reads::db::at(d, k).clone(),
        _ => Py::None,
    }
}

fn id(p: &Py) -> i64 {
    fusion_reads::db::i(&of(p, "id")).unwrap_or(0)
}

fn count(st: &fusion_catalogue::Store, table: &str) -> Result<Py> {
    fusion_reads::db::scalar(st, &format!("SELECT COUNT(*) FROM {table}"), &[])
}

#[test]
fn an_older_catalogue_reads_as_having_none_and_takes_its_first() -> Result<()> {
    let h = super::fixture("highlights-step")?;
    let st = h.store()?;
    schema::SCHEMA.upgrade(&st, 8)?;
    st.with(|db| {
        db.execute(
            "INSERT INTO resources(id, uid, kind, origin, name, mime, first_seen, updated) VALUES (900, 'u900', 'document', 'found', \
             'plan.pdf', 'application/pdf', 1, 1)",
            &[],
        )?;
        db.commit()
    })?;
    assert!(H::list(&st, Ref::Resource(900))?.is_empty());
    assert!(H::get(&st, 1).is_err());
    let one = H::add(
        &st,
        Ref::Resource(900),
        &sent(r#"{"page": 1, "rects": [[10, 20, 30, 40]], "quote": "the plan"}"#),
    )?;
    assert_eq!(of(&one, "title"), s("plan.pdf"));
    assert_eq!(H::list(&st, Ref::Resource(900))?.len(), 1);
    Ok(())
}

#[test]
fn a_highlight_is_kept_as_the_pdf_counts_and_listed_down_the_pages() -> Result<()> {
    let h = super::fixture("highlights-kept")?;
    let st = h.store()?;
    let r = Ref::Resource(file(&st, "a.pdf", "application/pdf")?);
    let low = H::add(
        &st,
        r,
        &sent(r#"{"page": 2, "rects": [[72, 100, 200, 112]], "quote": " low ", "color": "blue"}"#),
    )?;
    // (corners in either order, to a hundredth of a point)
    let high = H::add(
        &st,
        r,
        &sent(
            r#"{"kind": "area", "page": 2, "rects": [[300, 700.123, 72, 500]], "comment": "the zebra chart"}"#,
        ),
    )?;
    let first = H::add(
        &st,
        r,
        &sent(
            r#"{"page": 1, "rects": [[72, 50, 90, 60], [72, 38, 80, 48]], "quote": "over two lines"}"#,
        ),
    )?;
    let ids: Vec<i64> = H::list(&st, r)?.iter().map(id).collect();
    assert_eq!(ids, [id(&first), id(&high), id(&low)]);
    assert_eq!(of(&low, "quote"), s("low"));
    assert_eq!(of(&low, "color"), s("blue"));
    assert_eq!(of(&low, "image"), Py::None);
    assert_eq!(of(&first, "color"), s("yellow"));
    assert_eq!(
        of(&high, "image"),
        s(&format!("/api/resource-highlights/{}/image", id(&high)))
    );
    let at = H::place(&st, id(&high))?;
    assert_eq!((at.page, at.area), (2, true));
    assert_eq!(at.rects, [[72.0, 500.0, 300.0, 700.12]]);
    let recolored = H::recolor(&st, id(&low), &sent(r#"{"color": "pink"}"#))?;
    assert_eq!(of(&recolored, "color"), s("pink"));
    Ok(())
}

#[test]
fn what_isnt_a_place_on_a_pdf_is_refused() -> Result<()> {
    let h = super::fixture("highlights-refused")?;
    let st = h.store()?;
    let pdf = Ref::Resource(file(&st, "a.pdf", "application/pdf")?);
    let word = Ref::Resource(file(&st, "a.docx", "application/msword")?);
    let good = r#"{"page": 1, "rects": [[1, 1, 2, 2]], "quote": "a"}"#;
    assert!(H::add(&st, word, &sent(good)).is_err());
    assert!(H::add(&st, Ref::Resource(99_999), &sent(good)).is_err());
    for bad in [
        r#"{"rects": [[1, 1, 2, 2]], "quote": "a"}"#,
        r#"{"page": 0, "rects": [[1, 1, 2, 2]], "quote": "a"}"#,
        r#"{"page": 1, "quote": "a"}"#,
        r#"{"page": 1, "rects": [], "quote": "a"}"#,
        r#"{"page": 1, "rects": [[1, 1, 2]], "quote": "a"}"#,
        r#"{"page": 1, "rects": [[1, 1, 2, "2", 2]], "quote": "a"}"#,
        r#"{"page": 1, "rects": [[1, 1, 1, 2]], "quote": "a"}"#,
        r#"{"page": 1, "rects": [[1, 1, 1e300, 2]], "quote": "a"}"#,
        r#"{"page": 1, "rects": [[1, 1, 2, 2]], "quote": "  "}"#,
        r#"{"page": 1, "rects": [[1, 1, 2, 2]], "quote": "a", "color": "red"}"#,
        r#"{"kind": "oval", "page": 1, "rects": [[1, 1, 2, 2]]}"#,
        r#"{"kind": "area", "page": 1, "rects": [[1, 1, 2, 2], [3, 3, 4, 4]]}"#,
    ] {
        assert!(H::add(&st, pdf, &sent(bad)).is_err(), "{bad}");
    }
    assert!(H::list(&st, pdf)?.is_empty());
    Ok(())
}

#[test]
fn comments_are_found_by_search_and_go_with_their_highlight() -> Result<()> {
    let h = super::fixture("highlights-comments")?;
    let st = h.store()?;
    let r = Ref::Resource(file(&st, "a.pdf", "application/pdf")?);
    let found = |q: &str| -> Result<usize> {
        match crate::read::search_in(&st, q, &[], &[], 20)? {
            Py::Dict(d) => Ok(d
                .iter()
                .filter_map(|(_, v)| match v {
                    Py::List(l) => Some(l.len()),
                    _ => None,
                })
                .max()
                .unwrap_or(0)),
            _ => Ok(0),
        }
    };
    let mark =
        r#"{"page": 3, "rects": [[1, 1, 2, 2]], "quote": "a", "comment": "ask about zebrafish"}"#;
    let one = H::add(&st, r, &sent(mark))?;
    assert_eq!(found("zebrafish")?, 1);
    let one = H::comment(&st, id(&one), &sent(r#"{"text": "and quokkas"}"#))?;
    let Py::List(said) = of(&one, "comments") else {
        return Err(super::fail("no comments"));
    };
    assert_eq!(said.len(), 2);
    // someone tagged with @ is found by name, and the comment is listed on what mentions them
    let tagged = sent(r#"{"text": "ask [@Anna Lee](/graph/node/v5) about narwhals"}"#);
    H::comment_edit(&st, id(&said[0]), &tagged)?;
    assert_eq!(found("graph")?, 0);
    let at = fusion_reads::pages::mentions(&st, "v5")?;
    assert_eq!(at.len(), 1);
    assert_eq!(of(&at[0], "page_title"), s("ask @Anna Lee about narwhals"));
    assert_eq!(
        of(&at[0], "href"),
        s(&format!("/resource/x1?highlight={}", id(&one)))
    );
    H::comment_edit(
        &st,
        id(&said[0]),
        &sent(r#"{"text": "ask about narwhals"}"#),
    )?;
    assert_eq!((found("zebrafish")?, found("narwhals")?), (0, 1));
    assert!(H::comment(&st, id(&one), &sent(r#"{"text": " "}"#)).is_err());
    let left = H::comment_remove(&st, id(&said[1]))?;
    assert_eq!(found("quokkas")?, 0);
    assert!(matches!(of(&left, "comments"), Py::List(l) if l.len() == 1));
    H::remove(&st, id(&one))?;
    assert_eq!(found("narwhals")?, 0);
    assert_eq!(count(&st, "resource_comments")?, int(0));
    assert!(H::get(&st, id(&one)).is_err());
    // a number a note may hold is never given to another highlight
    let next = H::add(&st, r, &sent(mark))?;
    assert!(id(&next) > id(&one));
    // the file taken out of Fusion takes its highlights with it
    st.with(|db| {
        db.execute("DELETE FROM resources WHERE mime = 'application/pdf'", &[])?;
        db.commit()
    })?;
    assert_eq!(count(&st, "resource_highlights")?, int(0));
    assert_eq!(count(&st, "resource_comments")?, int(0));
    Ok(())
}
