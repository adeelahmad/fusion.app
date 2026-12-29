//! Screen datasets (SC part 3; ADR-052): which frames become examples, then a video's keyframes with their OCR text
//! through `data.frames`, `data.split`, the owner's decision, the freeze and the export, whose folder holds each row's
//! picture under its SHA-256.

use std::collections::BTreeMap;

use fusion_config::Result;
use fusion_datasets::export;
use fusion_datasets::mask::MaskSpan;
use fusion_datasets::rows::examples_of;
use fusion_datasets::store;
use fusion_flow::step::Values;
use fusion_resources::DerivedStore;
use fusion_resources::model::{self, NewDerivative, NewText};
use serde_json::{Value, json};

use super::llm::recording;
use super::{Kept, dir, env_for, fail, fixture, os, run_step};
use crate::screen_data::{Frames, Pick, Shot, examples, image_name};

fn shot(t: f64, n: u8, text: &str) -> Shot {
    Shot {
        t: Some(t),
        digest: format!("{n:02x}").repeat(32),
        mime: "image/jpeg".into(),
        text: text.into(),
    }
}

fn no_mask(t: &str) -> (String, Vec<MaskSpan>) {
    (t.to_string(), Vec::new())
}

#[test]
fn which_frames_become_examples() {
    let shots = [
        shot(0.0, 1, "Quarterly budget review"),
        shot(10.0, 2, "ok"),
        shot(20.0, 3, "Mail ali@example.com about the roof"),
        shot(30.0, 4, "Invoice 4721 approved today"),
    ];
    let pick = Pick {
        prompt: "Read the text on this screen.".into(),
        min_chars: 10,
        with_masked: false,
        max: 10,
    };
    let mask = |t: &str| -> (String, Vec<MaskSpan>) {
        match t.find("ali@example.com") {
            Some(at) => {
                let spans = vec![MaskSpan {
                    field: "output".into(),
                    start: at,
                    end: at + 7,
                    kind: "email".into(),
                    rule: "email".into(),
                    how: "pseudonym".into(),
                    mask: "[EMAIL]".into(),
                }];
                (t.replace("ali@example.com", "[EMAIL]"), spans)
            }
            None => (t.to_string(), Vec::new()),
        }
    };
    let got = examples(&shots, &pick, "screen-text", "data.frames@1", &mask);
    let outs: Vec<&str> = got.iter().map(|e| e.row.output.as_str()).collect();
    assert_eq!(
        outs,
        ["Quarterly budget review", "Invoice 4721 approved today"],
        "too short and masked left out"
    );
    let e = &got[0];
    assert_eq!(e.row.kind, "screen.read");
    assert_eq!(e.row.input, "Read the text on this screen.");
    assert_eq!(
        e.row.data["image"],
        json!(format!("images/{}.jpg", "01".repeat(32)))
    );
    assert_eq!(e.at.t0, Some(0.0));
    assert_eq!(e.dataset.as_deref(), Some("screen-text"));
    assert_eq!(e.digest, e.row.digest());

    // kept when asked, masked in the text; at most `max`
    let keep = Pick {
        with_masked: true,
        max: 2,
        ..pick
    };
    let got = examples(&shots, &keep, "screen-text", "data.frames@1", &mask);
    assert_eq!(got.len(), 2);
    assert_eq!(got[1].row.output, "Mail [EMAIL] about the roof");
    assert_eq!(
        got[1].row.pii.len(),
        1,
        "where the mask is, kept with the row"
    );
    assert_eq!(examples(&shots, &keep, "s", "x", &no_mask).len(), 2);
    assert_eq!(
        image_name(&"ab".repeat(32), "image/png"),
        format!("images/{}.png", "ab".repeat(32))
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn keyframes_to_an_exported_dataset_with_its_pictures() -> Result<()> {
    let d = dir("screen-data")?;
    let (home, api) = fixture(&d)?;
    let env = env_for(&api, &d);
    let r = recording(&api, 2)?;
    let st = api.store()?;
    // two keyframes with their pictures in the derived store and the text read on them
    let derived = DerivedStore::for_home(&home, &api.env);
    let memo = fusion_flow::memo::key("video.keyframes", 1, &json!({}), &BTreeMap::new(), "");
    let mut pictures = Vec::new();
    for (t, text) in [(1.0, "Quarterly budget review for the roof"), (7.0, "ok")] {
        let bytes = format!("\u{ff}\u{d8} a picture at {t}").into_bytes();
        let stored = derived.put(&memo, &format!("t{t}.jpg"), &bytes)?;
        let key = format!("t={t:010.3}");
        let mut k = NewDerivative::new(r.id, "keyframe", &key, "video.keyframes@1");
        k.t0 = Some(t);
        k.mime = Some("image/jpeg".into());
        k.file = Some(stored.file.clone());
        k.digest = Some(stored.digest.clone());
        let kid = model::add_derivative(&st, &k)?;
        let mut o = NewDerivative::new(r.id, "ocr", &key, "image.ocr@1");
        o.parent_id = Some(kid);
        let oid = model::add_derivative(&st, &o)?;
        model::add_text(
            &st,
            &NewText {
                resource_id: r.id,
                derivative_id: Some(oid),
                kind: "ocr".into(),
                t0: Some(t),
                page: None,
                lang: None,
                text: text.into(),
            },
        )?;
        pictures.push((stored.digest, bytes));
    }

    let out = run_step(
        &Frames::for_tests(),
        &env,
        &r,
        json!({"dataset": "screen-text"}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let made = examples_of(out.values.get("examples").unwrap_or(&Value::Null)).map_err(fail)?;
    assert_eq!(made.len(), 1, "the frame with little text is left out");
    assert_eq!(made[0].row.output, "Quarterly budget review for the roof");
    let name = format!("images/{}.jpg", pictures[0].0);
    assert_eq!(made[0].row.data["image"], json!(name));

    // into the draft, kept by the owner, frozen, exported with the picture beside the rows
    let split = crate::data::steps()
        .into_iter()
        .find(|s| s.spec().kind == "data.split")
        .ok_or_else(|| fail("no data.split"))?;
    run_step(
        split.as_ref(),
        &env,
        &r,
        json!({}),
        Values::from([("examples".to_string(), out.values["examples"].clone())]),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let ds = store::find(&st, "screen-text")?.ok_or_else(|| fail("no dataset"))?;
    let v1 = store::version(&st, ds.id, 1)?.ok_or_else(|| fail("no v1"))?;
    store::decide(&st, &v1, &[], Some((r.id, true)), "owner")?;
    let v1 = store::version(&st, ds.id, 1)?.ok_or_else(|| fail("no v1"))?;
    let store::Freeze::Frozen { .. } = store::freeze(&st, &v1, false)? else {
        return Err(fail("not frozen"));
    };
    let v1 = store::version(&st, ds.id, 1)?.ok_or_else(|| fail("no v1"))?;
    let ex = export::export(&st, &home, &ds, &v1, "jsonl")?;
    let copied = fusion_crypt::door::read(ex.dir.join(&name)).map_err(os)?;
    assert_eq!(copied, pictures[0].1, "the picture, as kept");
    let manifest: Value = serde_json::from_str(
        &fusion_crypt::door::read_to_string(ex.dir.join("manifest.json")).map_err(os)?,
    )
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(manifest["images"][0]["name"], json!(name));
    assert_eq!(manifest["images"][0]["sha256"], json!(pictures[0].0));
    let rows: Vec<Value> = ex
        .files
        .iter()
        .flat_map(|f| {
            fusion_crypt::door::read_to_string(ex.dir.join(&f.name))
                .unwrap_or_default()
                .lines()
                .filter_map(|l| serde_json::from_str(l).ok())
                .collect::<Vec<Value>>()
        })
        .collect();
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0]["data"]["image"], json!(name));

    // a row names a picture only as images/<sha256>.<ext>: nothing else is copied
    for bad in [
        "../secret.jpg",
        "images/../../x.jpg",
        "images/abc.jpg",
        "/etc/passwd",
    ] {
        assert_eq!(
            export::image_of(&json!({"data": {"image": bad}})),
            None,
            "{bad}"
        );
    }
    Ok(())
}
