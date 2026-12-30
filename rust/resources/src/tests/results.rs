//! Search over every node's results and the analysis view (P16, ADR-041): a node's derivatives, text and facts are
//! found by words and by `node:`, `label:`, `confidence:` and `kind:`, below the display threshold too, with no code
//! for that node anywhere; a file's analysis view puts each node in its own lane, its boxes on their frames.

use fusion_config::Result;
use pycompat::Py;

use super::{answer, fail, get, list, ok, s};
use crate::derived::DerivedStore;
use crate::model::{self, Kind, NewDerivative, NewResource, NewText, Origin, Source};
use crate::results::{Cmp, parse};

fn labels(page: &Py) -> Vec<String> {
    list(page, "hits")
        .iter()
        .map(|h| get(h, "label").to_str())
        .collect()
}

#[test]
fn the_query_reads_words_and_fields() -> Result<()> {
    let q = parse(
        r#"roof node:image.detect label:"red car" confidence:>=80% kind:faces is:image https://x.y/z"#,
    )?;
    assert_eq!(q.words, ["roof", "https://x.y/z"]);
    assert_eq!(q.nodes, ["image.detect"]);
    assert_eq!(q.labels, ["red car"]);
    assert_eq!(q.kinds, ["faces"]);
    assert_eq!(q.is, [Kind::Image]);
    assert_eq!(q.confidence, [(Cmp::Ge, 0.8)]);
    assert_eq!(parse("confidence:<0.3")?.confidence, [(Cmp::Lt, 0.3)]);
    assert_eq!(parse("confidence:0.5")?.confidence, [(Cmp::Ge, 0.5)]);
    assert!(parse("confidence:high").is_err());
    assert!(parse("role:painter").is_err());
    assert!(parse("is:sculpture").is_err());
    assert!(parse("label:").is_err());
    Ok(())
}

#[test]
fn every_nodes_results_are_found_and_drawn() -> Result<()> {
    let h = super::fixture("results")?;
    let st = h.store()?;
    let api = &h.api;
    let mut pic = NewResource::new(Kind::Image, Origin::Found);
    pic.path = Some("/photos/street.jpg".into());
    pic.name = Some("street.jpg".into());
    let (pid, _) = model::add(&st, &pic)?;
    // a plugin's frame, its detections (a list of items, one below the threshold), a face, OCR text and facts
    let store = DerivedStore::for_home(&h.home(), &api.env);
    let memo = super::store::key(11)?;
    let put = store.put(&memo, "frame.jpg", b"\xff\xd8\xffframe")?;
    let mut frame = NewDerivative::new(pid, "frame", "t=0", "plugin.cams.frames@1");
    frame.file = Some(put.file.clone());
    frame.mime = Some("image/jpeg".into());
    frame.t0 = Some(0.0);
    let fid = model::add_derivative(&st, &frame)?;
    let mut det = NewDerivative::new(pid, "detections", "t=0", "plugin.cams.detect@2");
    det.parent_id = Some(fid);
    det.t0 = Some(0.0);
    det.t1 = Some(1.0);
    det.data = Some(super::json(
        r#"[{"label": "car", "confidence": 0.91, "box": [0.1, 0.2, 0.3, 0.2]},
            {"label": "bicycle", "score": 0.32, "box": [0.6, 0.5, 0.1, 0.2]}]"#,
    )?);
    model::add_derivative(&st, &det)?;
    let mut face = NewDerivative::new(pid, "faces", "t=0", "plugin.cams.faces@1");
    face.parent_id = Some(fid);
    face.boxed = Some(super::json("[0.4, 0.1, 0.1, 0.15]")?);
    face.data = Some(super::json(
        r#"{"items": [{"label": "Ali", "confidence": 0.77}]}"#,
    )?);
    model::add_derivative(&st, &face)?;
    let mut ocr = NewDerivative::new(pid, "ocr", "", "image.ocr@1");
    ocr.data = Some(s("ROOF REPAIRS 0412"));
    let oid = model::add_derivative(&st, &ocr)?;
    model::add_text(
        &st,
        &NewText {
            resource_id: pid,
            derivative_id: Some(oid),
            kind: "ocr".into(),
            t0: None,
            page: None,
            lang: None,
            text: "Roof repairs, call 0412".into(),
        },
    )?;
    model::write_facts(
        &st,
        pid,
        Source::Model,
        "image.caption@1",
        &super::json(r#"{"description": "A street with a parked car"}"#)?,
        Some(0.66),
    )?;

    let q = |text: &str| ok(api, "GET /api/resources/results", &[], &[("q", text)]);
    // everything, most certain first; the bicycle below the threshold but there
    let all = q("")?;
    assert_eq!(labels(&all)[..3], ["car", "Ali", "bicycle"]);
    assert!(
        labels(&all).contains(&"ROOF REPAIRS 0412".to_string()),
        "{:?}",
        labels(&all)
    );
    let bike = &list(&all, "hits")[2];
    assert_eq!(get(bike, "below"), &Py::Bool(true));
    assert_eq!(get(bike, "node"), &s("plugin.cams.detect"));
    assert_eq!(get(bike, "ref"), &s(&format!("x{pid}")));
    assert_eq!(
        get(&list(&all, "hits")[0], "box").to_str(),
        "[0.1, 0.2, 0.3, 0.2]"
    );
    // field filters
    assert_eq!(labels(&q("node:plugin.cams.detect")?), ["car", "bicycle"]);
    assert_eq!(
        labels(&q("node:plugin.cams")?),
        ["car", "Ali", "bicycle", "None"]
    );
    assert_eq!(labels(&q("label:bic")?), ["bicycle"]);
    assert_eq!(labels(&q("confidence:>0.7")?), ["car", "Ali"]);
    assert_eq!(labels(&q("confidence:<0.5 node:plugin")?), ["bicycle"]);
    assert_eq!(labels(&q("kind:faces Ali")?), ["Ali"]);
    // what the person said about a find (fusion-confirm keeps it; a catalogue from before has none of it)
    assert!(labels(&q("confirmed:yes")?).is_empty());
    st.with(|db| {
        db.executescript(
            "CREATE TABLE confirm_finds (derivative_id INTEGER, item INTEGER, state TEXT);
             INSERT INTO confirm_finds SELECT id, 0, 'yes' FROM derivatives WHERE data LIKE '%\"car\"%';
             INSERT INTO confirm_finds SELECT id, 1, 'no' FROM derivatives WHERE data LIKE '%\"bicycle\"%';",
        )
    })?;
    assert_eq!(labels(&q("confirmed:yes")?), ["car"]);
    assert_eq!(labels(&q("confirmed:no")?), ["bicycle"]);
    assert_eq!(labels(&q("node:plugin.cams.detect")?), ["car"]);
    assert_eq!(
        get(&list(&q("label:car")?, "hits")[0], "confirmed"),
        &s("yes")
    );
    assert!(parse("confirmed:maybe").is_err());
    st.with(|db| db.executescript("DROP TABLE confirm_finds"))?;
    let facts = q("kind:facts parked")?;
    assert_eq!(list(&facts, "hits").len(), 1);
    assert_eq!(
        get(&list(&facts, "hits")[0], "confidence"),
        &Py::Float(0.66)
    );
    // words find what nodes read, too
    let text = q("0412 kind:ocr")?;
    assert!(
        list(&text, "hits")
            .iter()
            .any(|h| get(h, "source") == &s("text")),
        "{text:?}"
    );
    // one resource's, and a limit says there's more
    let one = ok(
        api,
        "GET /api/resources/results",
        &[],
        &[("q", "car"), ("of", &format!("x{pid}"))],
    )?;
    assert_eq!(labels(&one)[0], "car");
    let cut = ok(
        api,
        "GET /api/resources/results",
        &[],
        &[("q", ""), ("limit", "2")],
    )?;
    assert_eq!(
        (list(&cut, "hits").len(), get(&cut, "more")),
        (2, &Py::Bool(true))
    );
    let (status, _) = answer(
        api,
        "GET /api/resources/results",
        &[],
        &[("q", "confidence:lots")],
        "",
    );
    assert_eq!(status, 400);

    // the analysis view: a lane per node, boxes on their frame, the facts by node
    let a = ok(
        api,
        "GET /api/resources/{id}/analysis",
        &[("id", &format!("x{pid}"))],
        &[],
    )?;
    let lanes: Vec<String> = list(&a, "lanes")
        .iter()
        .map(|l| get(l, "node").to_str())
        .collect();
    assert_eq!(
        lanes,
        [
            "image.ocr",
            "plugin.cams.detect",
            "plugin.cams.faces",
            "plugin.cams.frames"
        ]
    );
    let detect = &list(&a, "lanes")[1];
    assert_eq!(get(detect, "count"), &Py::Int(2.into()));
    let frames = list(&a, "frames");
    assert_eq!(frames.len(), 1);
    assert_eq!(get(&frames[0], "id"), &Py::Int(fid.into()));
    assert!(
        get(&frames[0], "url")
            .to_str()
            .ends_with(&format!("/derivatives/{fid}/file"))
    );
    assert_eq!(get(&list(&a, "facts")[0], "node"), &s("image.caption"));
    // a recording with nothing found: no lanes; an unknown resource: 404
    let m = ok(
        api,
        "GET /api/resources/{id}/analysis",
        &[("id", "m1")],
        &[],
    )?;
    assert!(
        list(&m, "lanes")
            .iter()
            .all(|l| get(l, "node") == &s("transcribe"))
    );
    let (status, _) = answer(
        api,
        "GET /api/resources/{id}/analysis",
        &[("id", "x99999")],
        &[],
        "",
    );
    assert_eq!(status, 404);
    Ok(())
}

#[test]
fn a_file_is_found_by_its_path_or_added() -> Result<()> {
    let h = super::fixture("find")?;
    let api = &h.api;
    let st = h.store()?;
    let rec = fusion_reads::db::scalar(&st, "SELECT path FROM media WHERE id = 2", &[])?.to_str();
    let body = |p: &str, add: bool| {
        format!(
            r#"{{"path": {}, "add": {add}}}"#,
            pycompat::str_repr(p).replace('\'', "\"")
        )
    };
    let (status, found) = answer(
        api,
        "POST /api/resources/find",
        &[],
        &[],
        &body(&rec, false),
    );
    assert_eq!((status, get(&found, "ref")), (200, &s("m2")));
    let file = h.dir.0.join("notes.pdf");
    std::fs::write(&file, b"%PDF-1.4 tiny").map_err(super::os)?;
    let p = file.to_string_lossy().into_owned();
    let (status, _) = answer(api, "POST /api/resources/find", &[], &[], &body(&p, false));
    assert_eq!(status, 404);
    let (status, added) = answer(api, "POST /api/resources/find", &[], &[], &body(&p, true));
    assert_eq!((status, get(&added, "added")), (200, &Py::Bool(true)));
    let r = get(&added, "ref").to_str();
    let got = ok(api, "GET /api/resources/{id}", &[("id", &r)], &[])?;
    assert_eq!(
        (get(&got, "kind"), get(&got, "origin")),
        (&s("document"), &s("imported"))
    );
    // again: the same one, not added twice
    let (_, again) = answer(api, "POST /api/resources/find", &[], &[], &body(&p, true));
    assert_eq!(
        (get(&again, "ref").to_str(), get(&again, "added")),
        (r, &Py::Bool(false))
    );
    let (status, _) = answer(
        api,
        "POST /api/resources/find",
        &[],
        &[],
        &body("relative.pdf", true),
    );
    if status != 400 {
        return Err(fail(format!("a relative path: {status}")));
    }
    Ok(())
}
