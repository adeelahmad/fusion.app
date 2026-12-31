//! `image.ocr` (P10, P11; ADR-046): which lines are kept, the results shape and the parent each frame's OCR names;
//! then, with the models in `FUSION_TEST_OCR_DIR`, the step reading a picture ffmpeg draws here.

use std::path::PathBuf;
use std::process::Command;

use fusion_flow::ResourceView;
use fusion_flow::step::Values;
use fusion_vision::models;
use fusion_vision::ocr::Line;
use serde_json::json;

use super::{Kept, dir, env_for, fail, fixture, os, run_step};
use crate::vision::{Picture, ReadText, items, kept, outputs};
use fusion_config::Result;

fn line(text: &str, y: f64) -> Line {
    Line {
        text: text.into(),
        bbox: [0.1, y, 0.5, 0.1],
    }
}

#[test]
fn stray_marks_are_dropped() {
    let got = kept(
        vec![
            line("p", 0.0),
            line("Q3 budget", 0.2),
            line("—", 0.4),
            line("42", 0.6),
        ],
        2,
    );
    let texts: Vec<&str> = got.iter().map(|l| l.text.as_str()).collect();
    assert_eq!(texts, ["Q3 budget", "42"]);
}

#[test]
fn each_frame_is_one_result_under_its_keyframe() {
    let frame = |key: &str, t: f64| Picture {
        key: key.into(),
        t: Some(t),
        file: PathBuf::from("f.jpg"),
        keyframe: true,
    };
    let out = outputs(&[
        (
            frame("t=000010.000", 10.0),
            vec![line("Q3 budget", 0.1), line("Roof quote", 0.3)],
        ),
        (frame("t=000020.000", 20.0), Vec::new()),
    ]);
    assert_eq!(
        out.derivatives.len(),
        1,
        "a frame with no text leaves nothing"
    );
    let d = &out.derivatives[0];
    assert_eq!(
        (d.kind.as_str(), d.key.as_str(), d.t0),
        ("ocr", "t=000010.000", Some(10.0))
    );
    assert_eq!(d.parent.as_deref(), Some("keyframe:t=000010.000"));
    assert_eq!(
        d.data,
        Some(json!({"items": items(&[line("Q3 budget", 0.1), line("Roof quote", 0.3)])}))
    );
    assert_eq!(
        d.data.as_ref().and_then(|v| v.pointer("/items/0/box")),
        Some(&json!([0.1, 0.1, 0.5, 0.1]))
    );
    assert_eq!(out.texts.len(), 1);
    assert_eq!(out.texts[0].text, "Q3 budget\nRoof quote");
    assert_eq!(out.texts[0].t0, Some(10.0));
    assert_eq!(out.texts[0].derivative.as_deref(), Some("ocr:t=000010.000"));
    assert_eq!(
        out.values.get("text"),
        Some(&json!("Q3 budget\nRoof quote"))
    );

    // a picture of its own has no parent and no time
    let pic = Picture {
        key: "image".into(),
        t: None,
        file: PathBuf::from("p.png"),
        keyframe: false,
    };
    let out = outputs(&[(pic, vec![line("Invoice 4721", 0.5)])]);
    assert_eq!(out.derivatives[0].parent, None);
    assert_eq!(out.texts[0].t0, None);
}

#[tokio::test(flavor = "multi_thread")]
async fn the_step_reads_a_picture() -> Result<()> {
    let Some(models_from) = std::env::var_os("FUSION_TEST_OCR_DIR").map(PathBuf::from) else {
        eprintln!("skipped: FUSION_TEST_OCR_DIR isn't set");
        return Ok(());
    };
    let font = PathBuf::from("/usr/share/fonts/truetype/crosextra/Carlito-Regular.ttf");
    let Some(ff) = fusion_reads::tools::find("ffmpeg", "").filter(|_| font.is_file()) else {
        eprintln!("skipped: no ffmpeg or font to draw with");
        return Ok(());
    };
    let d = dir("vision-step")?;
    let (home, api) = fixture(&d)?;
    let to = models::dir_in(&home);
    std::fs::create_dir_all(&to).map_err(os)?;
    for (p, _) in [models::FINDER, models::READER, models::LETTERS] {
        std::fs::copy(models_from.join(p.name), to.join(p.name)).map_err(os)?;
    }
    let slide = d.0.join("slide.png");
    let ok = Command::new(ff)
        .args(["-v", "error", "-y", "-f", "lavfi", "-i", "color=white:size=900x240", "-frames:v", "1", "-vf"])
        .arg(format!(
            "drawtext=fontfile={}:text='Quarterly budget review':fontsize=48:fontcolor=black:x=60:y=80",
            font.display()
        ))
        .arg(&slide)
        .status()
        .map_err(os)?
        .success();
    if !ok {
        return Err(fail("ffmpeg couldn't draw the slide"));
    }
    let env = env_for(&api, &d);
    let r = ResourceView {
        id: 1,
        kind: "image".into(),
        path: Some(slide.to_string_lossy().into_owned()),
        ..ResourceView::default()
    };
    let out = run_step(
        &ReadText::for_tests(),
        &env,
        &r,
        json!({}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.derivatives.len(), 1, "{:?}", out.derivatives);
    assert_eq!(out.derivatives[0].key, "image");
    assert!(
        out.texts[0]
            .text
            .to_lowercase()
            .contains("quarterly budget review"),
        "{:?}",
        out.texts
    );
    Ok(())
}
