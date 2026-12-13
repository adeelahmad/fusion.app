//! The datasets that use a recording: through its own lines, a part of it, a file a flow made from it, and a run over
//! it; never another recording's rows. Invented rows in a copy of the fixture's catalogue.

use fusion_config::Result;
use fusion_reads::db;
use pycompat::Py;
use serde_json::{Value, json};

use super::{call, fail, fixture};
use crate::rows::{At, Example, Row, Trace};
use crate::store::{self, Origin};

fn example(q: &str, a: &str, at: At) -> Example {
    Example::new(
        Row::new("pair", q.into(), a.into()),
        at,
        Trace::default(),
        None,
    )
}

fn origin(resource_id: i64, media_id: Option<i64>) -> Origin {
    Origin {
        resource_id,
        media_id,
        run: Some("run-uses".into()),
        flow: Some("dataset-test@1".into()),
    }
}

fn slugs(v: &Value) -> Vec<String> {
    v["datasets"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|d| d["slug"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default()
}

#[test]
fn datasets_that_use_a_recording() -> Result<()> {
    let h = fixture("uses")?;
    let api = &h.api;

    // before any dataset: nothing, and no table made by asking
    let (s, b) = call(
        api,
        "GET /api/resources/{id}/datasets",
        &[("id", "m2")],
        &[],
        "",
    );
    assert_eq!((s, b["datasets"].clone()), (200, json!([])));
    let (s, _) = call(
        api,
        "GET /api/resources/{id}/datasets",
        &[("id", "nope")],
        &[],
        "",
    );
    assert_eq!(s, 400);

    let st = api.store()?;
    let rec = fusion_resources::model::for_media(&st, 2)?;
    let other = fusion_resources::model::for_media(&st, 5)?;
    // a part of the recording (as an attachment is), and a file a flow catalogued from it
    let mut nr = fusion_resources::model::NewResource::new(
        fusion_resources::model::Kind::Image,
        fusion_resources::model::Origin::Part,
    );
    nr.name = Some("cover.jpg".into());
    nr.path = Some("/invented/cover.jpg".into());
    let (part, _) = fusion_resources::model::add(&st, &nr)?;
    db::exec(
        &st,
        "UPDATE resources SET parent_id = ? WHERE id = ?",
        &[Py::Int(rec.into()), Py::Int(part.into())],
    )?;
    let mut nr = fusion_resources::model::NewResource::new(
        fusion_resources::model::Kind::Document,
        fusion_resources::model::Origin::Made,
    );
    nr.name = Some("subtitles.srt".into());
    nr.path = Some("/invented/subtitles.srt".into());
    let (made, _) = fusion_resources::model::add(&st, &nr)?;
    db::exec(
        &st,
        "INSERT INTO flow_commits(run, item, node, resource_id, vals, memo, children, at) VALUES ('r1', 1, 'n', ?, NULL, NULL, ?, 1)",
        &[Py::Int(rec.into()), Py::Str(format!("[{made}]"))],
    )?;

    for slug in ["lines-qa", "parts-qa", "made-qa", "other-qa"] {
        store::create(&st, slug, slug, None, None, None)?;
    }
    let lines = At {
        idx0: Some(3),
        idx1: Some(5),
        t0: Some(12.5),
        t1: Some(19.0),
        passage: None,
    };
    store::stage(
        &st,
        "lines-qa",
        &[example("What was planned?", "A trip to the coast.", lines)],
        &origin(rec, Some(2)),
        store::REVIEW,
    )?;
    store::stage(
        &st,
        "parts-qa",
        &[example(
            "What is on the cover?",
            "A red kite.",
            At::default(),
        )],
        &origin(part, None),
        store::REVIEW,
    )?;
    store::stage(
        &st,
        "made-qa",
        &[example(
            "What do the subtitles say?",
            "Hello there.",
            At::default(),
        )],
        &origin(made, None),
        store::REVIEW,
    )?;
    store::stage(
        &st,
        "other-qa",
        &[example(
            "Another recording?",
            "Yes, number five.",
            At::default(),
        )],
        &origin(other, Some(5)),
        store::REVIEW,
    )?;

    let (s, b) = call(
        api,
        "GET /api/resources/{id}/datasets",
        &[("id", "m2")],
        &[],
        "",
    );
    assert_eq!(s, 200, "{b}");
    let mut got = slugs(&b);
    got.sort();
    assert_eq!(got, ["lines-qa", "made-qa", "parts-qa"], "{b}");
    assert_eq!(b["resource"], json!(format!("x{rec}")));
    let hows: Vec<&str> = b["related"]
        .as_array()
        .ok_or_else(|| fail("related"))?
        .iter()
        .filter_map(|r| r["how"].as_str())
        .collect();
    assert_eq!(hows, ["this", "part", "made"], "{b}");

    let find = |slug: &str| -> Result<Value> {
        b["datasets"]
            .as_array()
            .and_then(|a| a.iter().find(|d| d["slug"] == slug).cloned())
            .ok_or_else(|| fail(format!("no {slug}")))
    };
    let d = find("lines-qa")?;
    assert_eq!(d["href"], json!("/datasets/lines-qa"));
    assert_eq!(
        d["versions"],
        json!([{"version": 1, "state": "draft", "rows": 1, "href": "/datasets/lines-qa?v=1&tab=rows"}])
    );
    let r = &d["rows"][0];
    assert_eq!(
        (
            r["via"]["how"].clone(),
            r["via"]["lines"].clone(),
            r["via"]["t0"].clone()
        ),
        (json!("this"), json!([3, 5]), json!(12.5))
    );
    assert_eq!(
        (r["input"].clone(), r["state"].clone(), r["seq"].clone()),
        (json!("What was planned?"), json!("review"), json!(1))
    );
    assert_eq!(find("parts-qa")?["rows"][0]["via"]["how"], json!("part"));
    assert_eq!(
        find("made-qa")?["rows"][0]["via"]["resource"],
        json!(format!("x{made}"))
    );
    assert_eq!(find("made-qa")?["rows"][0]["via"]["how"], json!("made"));

    // the same through the resource's own address; the part sees only its own
    let (_, x) = call(
        api,
        "GET /api/resources/{id}/datasets",
        &[("id", &format!("x{rec}"))],
        &[],
        "",
    );
    assert_eq!(x["datasets"].as_array().map(Vec::len), Some(3));
    let (_, p) = call(
        api,
        "GET /api/resources/{id}/datasets",
        &[("id", &format!("x{part}"))],
        &[],
        "",
    );
    assert_eq!(slugs(&p), ["parts-qa"]);
    let (_, o) = call(
        api,
        "GET /api/resources/{id}/datasets",
        &[("id", "m5")],
        &[],
        "",
    );
    assert_eq!(slugs(&o), ["other-qa"]);
    Ok(())
}
