//! The shot nodes and scene search (ADR-089): each piece on its own, then the nodes in a row over a real video
//! ffmpeg makes here (a red card, a moving test pattern, a blue card), with CLIP stood in for as `images.rs` does.

use std::collections::BTreeMap;
use std::path::Path;
use std::process::Command;

use fusion_config::Result;
use fusion_flow::step::{StepOutputs, Values};
use fusion_flow::{ResourceView, Resources};
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueResources};
use pycompat::Py;
use serde_json::{Map, Value, json};

use super::{Kept, dir, env_for, fail, fixture, os, run_step};
use crate::shots::{self, Pick};
use crate::{builtin, clips, scenes};

fn obj(v: Value) -> Map<String, Value> {
    v.as_object().cloned().unwrap_or_default()
}

#[test]
fn even_stretches() {
    assert_eq!(
        shots::segments_of(25.0, 10.0, 2.0),
        vec![(0.0, 10.0), (10.0, 20.0), (20.0, 25.0)]
    );
    assert_eq!(
        shots::segments_of(21.0, 10.0, 2.0),
        vec![(0.0, 10.0), (10.0, 21.0)],
        "a 1 s tail joins the one before"
    );
    assert_eq!(shots::segments_of(4.0, 10.0, 2.0), vec![(0.0, 4.0)]);
    assert!(shots::segments_of(0.0, 10.0, 2.0).is_empty());
}

#[test]
fn shots_read_any_shape() {
    let s = shots::shots_of(Some(
        &json!([{"start": 0, "end": 4}, [4, 8], {"end": 3}, {"start": 8, "shot": 9}]),
    ));
    assert_eq!(s.len(), 3, "a shot without a start is left out");
    assert_eq!(s[0]["shot"], json!(1));
    assert_eq!(s[1]["start"], json!(4));
    assert_eq!(s[1]["keys"], json!([]));
    assert_eq!(s[2]["shot"], json!(9), "a number it had stays");
    let wrapped = shots::shots_of(Some(&json!({"scenes": [{"start": 1}]})));
    assert_eq!(wrapped.len(), 1);
}

#[test]
fn frames_picked_for_each_shot() {
    let shots = vec![
        obj(json!({"start": 0.0, "end": 4.0, "shot": 1})),
        obj(json!({"start": 4.0, "end": 4.3, "shot": 2})),
        obj(json!({"start": 4.3, "end": null, "shot": 3})),
    ];
    let frames: Vec<(String, f64)> = (0..10).map(|i| (format!("t={i}"), f64::from(i))).collect();
    let mid = shots::pick_frames(&shots, &frames, Pick::Middle);
    assert_eq!(mid[0], vec![("t=2".to_string(), 2.0)]);
    assert_eq!(
        mid[1],
        vec![("t=4".to_string(), 4.0)],
        "a short shot gets the frame nearest its middle"
    );
    assert_eq!(mid[2].len(), 1);
    let fml = shots::pick_frames(&shots, &frames, Pick::FirstMiddleLast);
    assert_eq!(
        fml[0].iter().map(|f| f.0.as_str()).collect::<Vec<_>>(),
        vec!["t=0", "t=2", "t=3"]
    );
    let all = shots::pick_frames(&shots, &frames, Pick::All);
    assert_eq!(all[0].len(), 4);
    assert_eq!(all[2].len(), 5, "an open end runs to the last frame");
}

#[test]
fn filters_and_scores() {
    let s = obj(json!({"start": 0, "end": 5, "aesthetic": 5.5, "motion": 0.001}));
    let at_least = obj(json!({"aesthetic": 5}));
    let none = Map::new();
    assert!(shots::passes(&s, 1.0, 0.0, &at_least, &none, false));
    assert!(
        !shots::passes(&s, 6.0, 0.0, &at_least, &none, false),
        "too short"
    );
    assert!(
        !shots::passes(&s, 1.0, 4.0, &at_least, &none, false),
        "too long"
    );
    assert!(
        !shots::passes(&s, 1.0, 0.0, &obj(json!({"motion": 0.01})), &none, false),
        "too still"
    );
    assert!(
        shots::passes(&s, 1.0, 0.0, &none, &obj(json!({"watermark": 0.5})), false),
        "no watermark score: passes"
    );
    assert!(
        !shots::passes(&s, 1.0, 0.0, &none, &obj(json!({"watermark": 0.5})), true),
        "strict: dropped"
    );

    let p = shots::zero_shot(&[1.0, 0.0], &[vec![1.0, 0.0], vec![0.0, 1.0]]);
    assert!(
        p[0] > 0.99 && (p.iter().sum::<f32>() - 1.0).abs() < 1e-5,
        "{p:?}"
    );
    let m = shots::mean_unit(&[&vec![1.0, 0.0], &vec![0.0, 1.0]]).unwrap_or_default();
    assert!((m[0] - m[1]).abs() < 1e-6 && (m[0] * m[0] + m[1] * m[1] - 1.0).abs() < 1e-5);
    assert_eq!(shots::mean_unit(&[]), None);
    assert!((shots::grey_change(&[0, 255], &[255, 255]) - 0.5).abs() < 1e-9);
    assert_eq!(shots::grey_change(&[1, 2], &[1]), 0.0);

    // LAION's head: 512 weights; any unit vector scores somewhere sensible, a vector of another size not at all
    let v: Vec<f32> = (0..512)
        .map(|i| if i % 2 == 0 { 1.0 } else { -1.0 })
        .collect();
    let n = (512f32).sqrt();
    let unit: Vec<f32> = v.iter().map(|x| x / n).collect();
    let a = shots::aesthetic(&unit).unwrap_or(f32::NAN);
    assert!((-5.0..15.0).contains(&a), "{a}");
    assert_eq!(shots::aesthetic(&[1.0, 0.0, 0.0]), None);
}

#[test]
fn a_vision_model_is_shown_the_shots_frames() {
    let m = shots::shot_messages(
        "what happens?",
        &[
            "data:image/jpeg;base64,AA".into(),
            "data:image/jpeg;base64,AB".into(),
        ],
    );
    let j = pycompat::to_json(&m[0]);
    assert_eq!(j["role"], "user");
    assert_eq!(j["content"][0]["text"], "what happens?");
    assert_eq!(
        j["content"][2]["image_url"]["url"],
        "data:image/jpeg;base64,AB"
    );
}

#[test]
fn the_four_video_workflows_are_built_in() -> Result<()> {
    let flows = builtin::flows().map_err(|p| fail(format!("{p:?}")))?;
    let kinds: std::collections::HashSet<String> = crate::steps()
        .iter()
        .map(|s| s.spec().kind.clone())
        .collect();
    for id in [
        builtin::VIDEO_BY_FRAMES,
        builtin::VIDEO_BY_SHOTS,
        builtin::VIDEO_SCENES,
        builtin::VIDEO_DATASET,
    ] {
        let f = flows
            .iter()
            .find(|f| f.id == id)
            .ok_or_else(|| fail(format!("no {id}")))?;
        assert!(builtin::is_builtin(id) && builtin::RESERVED.contains(&id));
        for n in &f.nodes {
            assert!(kinds.contains(&n.step), "{id}: no step {}", n.step);
        }
    }
    let scenes_flow = builtin::video_scenes_json();
    assert_eq!(
        scenes_flow["triggers"],
        json!(["media.added", "resource.added", "manual"]),
        "scene search indexes new videos"
    );
    assert_eq!(
        builtin::video_by_frames_json()["triggers"],
        json!(["manual"])
    );
    let frames_flow = builtin::video_by_frames_json();
    assert!(
        frames_flow["nodes"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|n| n["step"] == "asr.whisper"),
        "its sound is transcribed"
    );
    Ok(())
}

#[test]
fn a_video_training_set_on_disk() -> Result<()> {
    let d = dir("shots-dataset-files")?;
    let clip = d.0.join("a.mp4");
    std::fs::write(&clip, b"not really a video").map_err(os)?;
    let out = d.0.join("set");
    shots::write_video_dataset(
        &out,
        &[shots::DatasetShot {
            file: clip,
            name: "x1-shot-001.mp4".into(),
            caption: "a red card,\n \"still\"".into(),
            meta: json!({"shot": 1, "aesthetic": 5.1}),
        }],
    )
    .map_err(os)?;
    let read = |n: &str| std::fs::read_to_string(out.join(n)).unwrap_or_default();
    assert_eq!(read("videos.txt"), "videos/x1-shot-001.mp4\n");
    assert_eq!(
        read("prompts.txt"),
        "a red card, \"still\"\n",
        "one line a caption"
    );
    assert_eq!(
        read("metadata.csv"),
        "file_name,text\nvideos/x1-shot-001.mp4,\"a red card, \"\"still\"\"\"\n"
    );
    assert!(read("metadata.jsonl").contains("\"file_name\":\"videos/x1-shot-001.mp4\""));
    assert!(read("shots.jsonl").contains("\"aesthetic\":5.1"));
    assert!(out.join("videos/x1-shot-001.mp4").is_file());
    Ok(())
}

// ------------------------------------------------------------------------------------------------ over a real video

fn make_video(ff: &str, out: &Path) -> Result<()> {
    let ok = Command::new(ff)
        .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"])
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=c=red:size=320x240:rate=10:duration=4",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "testsrc2=size=320x240:rate=10:duration=4",
        ])
        .args([
            "-f",
            "lavfi",
            "-i",
            "color=c=blue:size=320x240:rate=10:duration=4",
        ])
        .args([
            "-filter_complex",
            "[0:v][1:v][2:v]concat=n=3:v=1:a=0,format=yuv420p[v]",
        ])
        .args(["-map", "[v]", "-c:v", "mpeg4", "-q:v", "3"])
        .arg(out)
        .status()
        .map_err(os)?
        .success();
    if !ok {
        return Err(fail("ffmpeg couldn't make the video"));
    }
    Ok(())
}

/// The derivatives a step gave back, kept in the catalogue as the runner would.
fn keep(
    api: &fusion_reads::api::Api,
    home: &Path,
    r: &ResourceView,
    step: &str,
    out: &StepOutputs,
) -> Result<()> {
    let st = api.store()?;
    let derived = DerivedStore::for_home(home, &api.env);
    let memo = fusion_flow::memo::key(step, 1, &json!({}), &BTreeMap::new(), "");
    for x in &out.derivatives {
        let mut k = fusion_resources::model::NewDerivative::new(
            r.id,
            &x.kind,
            &x.key,
            &format!("{step}@1"),
        );
        k.t0 = x.t0;
        k.t1 = x.t1;
        k.mime = x.mime.clone();
        if let Some(f) = &x.file {
            let bytes = std::fs::read(f).map_err(os)?;
            let name = format!("{}-{}", x.kind, x.key.replace('=', "_"));
            let stored = derived.put(&memo, &name, &bytes)?;
            k.file = Some(stored.file.clone());
            k.digest = Some(stored.digest.clone());
        }
        k.data = x.data.as_ref().map(|d| Py::Str(d.to_string()));
        fusion_resources::model::add_derivative(&st, &k)?;
    }
    Ok(())
}

fn stand_in_clip() {
    super::stand_in_models();
    super::stand_in_words();
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn shots_from_cuts_to_scene_search_and_a_training_set() -> Result<()> {
    let Some(ff) = fusion_reads::tools::find("ffmpeg", "") else {
        eprintln!("no ffmpeg here: skipped");
        return Ok(());
    };
    stand_in_clip();
    let d = dir("shots-video")?;
    let (home, api) = fixture(&d)?;
    let env = env_for(&api, &d);
    let file = d.0.join("cards.mp4");
    make_video(&ff, &file)?;
    let st = api.store()?;
    let got = fusion_resources::model::find_path(&st, &file.to_string_lossy(), true)?;
    let rid: i64 = pycompat::to_json(&got)["ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('x'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail("the video wasn't added"))?;
    let r = CatalogueResources::new(engine::open(&api.db_path())?)
        .views(&[rid])
        .map_err(fail)?
        .into_iter()
        .next()
        .ok_or_else(|| fail("no view"))?;
    let run = |out: std::result::Result<StepOutputs, fusion_flow::StepError>| {
        out.map_err(|e| fail(e.to_string()))
    };

    // even stretches: 5 s each, the 2 s tail joined
    let out = run(run_step(
        &shots::Segments::new(),
        &env,
        &r,
        json!({"every_s": 5, "min_s": 3}),
        Values::new(),
        &Kept::default(),
    )
    .await)?;
    let spans: Vec<(f64, f64)> = out.values["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| {
            (
                s["start"].as_f64().unwrap_or(-1.0),
                s["end"].as_f64().unwrap_or(-1.0).round(),
            )
        })
        .collect();
    assert_eq!(spans, vec![(0.0, 5.0), (5.0, 12.0)], "{:?}", out.values);

    // a frame a second, kept as the runner keeps them; the shot cuts
    let frames_out = run(run_step(
        &clips::Frames::new(),
        &env,
        &r,
        json!({"every_s": 1, "max_px": 160}),
        Values::new(),
        &Kept::default(),
    )
    .await)?;
    keep(&api, &home, &r, "video.frames", &frames_out)?;
    let frames = frames_out.values["frames"].clone();
    let cuts = run(run_step(
        &clips::Cuts::new(),
        &env,
        &r,
        json!({}),
        Values::new(),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(
        cuts.values["scenes"].as_array().map_or(0, Vec::len),
        3,
        "{:?}",
        cuts.values
    );

    // the frames of each shot: its middle one
    let picked = run(run_step(
        &shots::ShotFrames::new(),
        &env,
        &r,
        json!({"pick": "middle"}),
        Values::from([
            ("scenes".to_string(), cuts.values["scenes"].clone()),
            ("frames".to_string(), frames.clone()),
        ]),
        &Kept::default(),
    )
    .await)?;
    let scenes_v = picked.values["scenes"].clone();
    assert!(
        scenes_v
            .as_array()
            .into_iter()
            .flatten()
            .all(|s| s["keys"].as_array().map_or(0, Vec::len) == 1),
        "{scenes_v}"
    );

    // motion: the cards are still, the test pattern moves
    let moved = run(run_step(
        &shots::ShotMotion::new(),
        &env,
        &r,
        json!({}),
        Values::from([
            ("scenes".to_string(), scenes_v.clone()),
            ("frames".to_string(), frames.clone()),
        ]),
        &Kept::default(),
    )
    .await)?;
    let m: Vec<f64> = moved.values["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|s| s["motion"].as_f64().unwrap_or(-1.0))
        .collect();
    assert!(m[0] < 0.01 && m[2] < 0.01 && m[1] > m[0], "{m:?}");

    // shot vectors: three in the index; words and a picture find the right shot
    let embedded = run(run_step(
        &shots::ShotEmbed::new(),
        &env,
        &r,
        json!({}),
        Values::from([("scenes".to_string(), scenes_v.clone())]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(embedded.values["facts"]["shots_indexed"], json!(3));
    let red = scenes::by_words(&st, "something red", 5, 0.0).map_err(|e| fail(e.message))?;
    assert_eq!(red["scenes"][0]["shot"], json!(1), "{red}");
    assert_eq!(red["scenes"][0]["resource"], json!(format!("x{rid}")));
    assert!(
        red["scenes"][0]["image"]
            .as_str()
            .is_some_and(|i| i.contains("/derivatives/")),
        "{red}"
    );
    assert_eq!(red["indexed"], json!({"videos": 1, "shots": 3}));
    let mut png = Vec::new();
    fusion_images::image::DynamicImage::ImageRgb8(fusion_images::image::RgbImage::from_pixel(
        32,
        32,
        fusion_images::image::Rgb([0, 0, 255]),
    ))
    .write_to(
        &mut std::io::Cursor::new(&mut png),
        fusion_images::image::ImageFormat::Png,
    )
    .map_err(|e| fail(e.to_string()))?;
    let blue = scenes::by_image(&st, &png, 5, 0.0).map_err(|e| fail(e.message))?;
    assert_eq!(blue["scenes"][0]["shot"], json!(3), "{blue}");
    // indexed again: replaced, not added to
    run(run_step(
        &shots::ShotEmbed::new(),
        &env,
        &r,
        json!({}),
        Values::from([("scenes".to_string(), scenes_v.clone())]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(scenes::indexed(&st)?, json!({"videos": 1, "shots": 3}));

    // labels from the person's own list
    let labelled = run(run_step(
        &shots::ShotClassify::new(),
        &env,
        &r,
        json!({"groups": {"card": ["red", "blue", "green"]}, "min_p": 0.3}),
        Values::from([("scenes".to_string(), scenes_v.clone())]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(
        labelled.values["scenes"][0]["labels"][0]["label"], "red",
        "{:?}",
        labelled.values
    );
    assert_eq!(labelled.values["scenes"][2]["labels"][0]["label"], "blue");
    assert!(
        labelled
            .texts
            .iter()
            .any(|t| t.kind == "tag" && t.text == "red")
    );

    // like a picture's words: only the blue shot
    let liked = run(run_step(
        &shots::FramesLike::new(),
        &env,
        &r,
        json!({"words": "a blue card", "min": 0.5}),
        Values::from([
            ("scenes".to_string(), scenes_v.clone()),
            ("frames".to_string(), frames.clone()),
        ]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(
        liked.values["scenes"].as_array().map_or(0, Vec::len),
        1,
        "{:?}",
        liked.values
    );
    assert_eq!(liked.values["scenes"][0]["shot"], json!(3));

    // filter, clip, export: the still cards dropped by motion, the moving one exported with its clip
    let kept = run(run_step(
        &shots::ShotFilter::new(),
        &env,
        &r,
        json!({"at_least": {"motion": 0.01}}),
        Values::from([("scenes".to_string(), moved.values["scenes"].clone())]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(kept.values["facts"], json!({"kept": 1, "dropped": 2}));
    let clipped = run(run_step(
        &shots::ShotClips::new(),
        &env,
        &r,
        json!({}),
        Values::from([("scenes".to_string(), kept.values["scenes"].clone())]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(clipped.derivatives.len(), 1);
    assert_eq!(clipped.derivatives[0].key, "shot=002");
    keep(&api, &home, &r, "shots.clips", &clipped)?;
    let mut with_caption = clipped.values["scenes"].clone();
    with_caption[0]["caption"] = json!("a moving test pattern");
    let exported = run(run_step(
        &shots::ExportVideoDataset::new(),
        &env,
        &r,
        json!({"name": "cards", "prefix": "TESTCARD"}),
        Values::from([("scenes".to_string(), with_caption)]),
        &Kept::default(),
    )
    .await)?;
    assert_eq!(exported.values["facts"]["exported"]["clips"], json!(1));
    let folder = std::path::PathBuf::from(
        exported.values["folder"]["path"]
            .as_str()
            .unwrap_or_default(),
    );
    assert_eq!(
        std::fs::read_to_string(folder.join("prompts.txt")).map_err(os)?,
        "TESTCARD a moving test pattern\n"
    );
    assert!(
        folder
            .join(format!("videos/x{rid}-shot-002.mp4"))
            .metadata()
            .map_err(os)?
            .len()
            > 1000
    );
    // the clip shows on the scene hit
    let again = scenes::by_words(&st, "a test pattern", 5, -1.0).map_err(|e| fail(e.message))?;
    let two = again["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|s| s["shot"] == json!(2))
        .cloned()
        .unwrap_or_default();
    assert!(
        two["clip"]
            .as_str()
            .is_some_and(|c| c.contains("/derivatives/")),
        "{again}"
    );
    Ok(())
}
