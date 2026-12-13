//! The atomic nodes from the owner's analysis scripts (ADR-087): each piece on its own, then as a step over real
//! videos ffmpeg makes here and pictures drawn here.

use std::path::Path;
use std::process::Command;

use fusion_flow::ResourceView;
use fusion_flow::step::Values;
use fusion_images::image::{Rgb, RgbImage};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use super::{Kept, dir, env_for, fail, fixture, os, run_step};
use crate::clips::{self, MotionMethod, Seen};
use crate::{export, picture_ops, sound, words};
use fusion_config::Result;

fn ffmpeg() -> Option<String> {
    fusion_reads::tools::find("ffmpeg", "")
}

/// A video from lavfi sources end to end, 320x240 at 10 fps.
fn make_video(ff: &str, out: &Path, parts: &[(&str, u32)]) -> Result<()> {
    let mut cmd = Command::new(ff);
    cmd.args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y"]);
    for (src, secs) in parts {
        cmd.args(["-f", "lavfi", "-i"]).arg(format!(
            "{src}{}size=320x240:rate=10:duration={secs}",
            if src.contains('=') { ':' } else { '=' }
        ));
    }
    let n = parts.len();
    let inputs: String = (0..n).map(|i| format!("[{i}:v]")).collect();
    cmd.args(["-filter_complex"])
        .arg(format!("{inputs}concat=n={n}:v=1:a=0,format=yuv420p[v]"))
        .args(["-map", "[v]", "-c:v", "mpeg4", "-q:v", "3"])
        .arg(out);
    if !cmd.status().map_err(os)?.success() {
        return Err(fail(format!("ffmpeg couldn't make {}", out.display())));
    }
    Ok(())
}

fn video(path: &Path) -> ResourceView {
    ResourceView {
        id: 1,
        kind: "video".into(),
        path: Some(path.to_string_lossy().into_owned()),
        ..ResourceView::default()
    }
}

// ------------------------------------------------------------------------------------------------ video

#[test]
fn shots_and_params() -> Result<()> {
    assert_eq!(
        clips::shots_of(&[4.0, 8.0, 8.3], Some(12.0), 1.0),
        vec![(0.0, Some(4.0)), (4.0, Some(8.0)), (8.0, Some(12.0))],
        "a cut 0.3 s after another is the same shot"
    );
    assert_eq!(clips::shots_of(&[], None, 1.0), vec![(0.0, None)]);
    assert_eq!(
        clips::shots_of(&[5.0, 11.5], Some(12.0), 1.0),
        vec![(0.0, Some(5.0)), (5.0, Some(12.0))],
        "a last shot shorter than the shortest joins the one before"
    );
    let said = "  Duration: 00:01:02.50, start: 0.000000, bitrate: 3 kb/s";
    assert_eq!(clips::duration_said(said), Some(62.5));
    let s = clips::frames_sampling(&json!({"fps": 4})).map_err(|e| fail(e.to_string()))?;
    assert!((s.every_s - 0.25).abs() < 1e-9 && s.scene == 0.0 && s.dedupe == 0);
    assert!(clips::frames_sampling(&json!({"every_s": 0.001})).is_err());
    assert_eq!(
        clips::span_of(Some(&json!({"spans": [[1.5, 3.0]]}))),
        Some((1.5, Some(3.0)))
    );
    assert_eq!(
        clips::span_of(Some(&json!({"start": 2, "end": 4}))),
        Some((2.0, Some(4.0)))
    );
    assert_eq!(clips::span_of(Some(&json!([7]))), Some((7.0, None)));
    assert_eq!(
        clips::summary_parts(
            &[(0.0, Some(10.0)), (10.0, Some(11.0)), (11.0, None)],
            3.0,
            0
        ),
        vec![(0.0, 3.0), (10.0, 11.0), (11.0, 14.0)]
    );
    assert_eq!(clips::summary_parts(&[(0.0, None); 10], 1.0, 3).len(), 3);
    Ok(())
}

#[test]
fn the_keyframe_rule_split_out() {
    // the same rule video.keyframes drops frames by, now frames.dedupe's too
    let looks = [(0u64, 10u8), (1, 10), (0xffff_0000_0000_0000, 10), (3, 200)];
    assert_eq!(
        crate::video::keep_mask(&looks, 2),
        vec![true, false, true, true]
    );
    assert_eq!(crate::video::keep_mask(&looks, 0), vec![true; 4]);
}

#[test]
fn motion_scores_events_and_stills() {
    // 10 samples of 2x2 grey: still, then one jump at the 5th, then still again
    let mut grey = Vec::new();
    for i in 0..10u8 {
        let v = if i < 5 { 0 } else { 255 };
        grey.extend([v; 4]);
    }
    let m = clips::motion_of(&grey, 2, 0.5, MotionMethod::Diff, 1.5, 0.02, 0.004, 1.0);
    assert_eq!(m.scores.len(), 9);
    assert_eq!(m.peak, 1.0);
    assert_eq!(
        m.events,
        vec![(2.0, 2.5)],
        "the jump between the 5th and 6th looks"
    );
    assert_eq!(m.still, vec![(0.0, 2.0), (2.5, 4.5)]);
    assert_eq!(
        clips::change(
            &[0, 0, 255, 255],
            &[0, 0, 255, 255],
            MotionMethod::Histogram
        ),
        0.0
    );
    assert!(clips::change(&[0; 4], &[255; 4], MotionMethod::Histogram) > 0.99);
}

#[test]
fn tracks_follow_overlapping_boxes() {
    let seen = |t: f64, label: &str, x: f64| Seen {
        t,
        label: label.into(),
        bbox: [x, 0.1, 0.2, 0.2],
    };
    let found = clips::track(
        &[
            seen(0.0, "car", 0.10),
            seen(0.0, "person", 0.70),
            seen(1.0, "car", 0.15),
            seen(1.0, "person", 0.72),
            seen(2.0, "car", 0.20),
            // a car far away: another car
            seen(2.0, "car", 0.75),
            // missed at 3, back at 4: the same car (one frame missed is within the gap)
            seen(4.0, "car", 0.22),
        ],
        0.3,
        2,
    );
    let summary: Vec<(String, usize)> = found
        .iter()
        .map(|t| (t.label.clone(), t.boxes.len()))
        .collect();
    assert_eq!(
        summary,
        vec![("car".into(), 4), ("person".into(), 2), ("car".into(), 1)],
        "{found:?}"
    );
    assert!((clips::iou(&[0.0, 0.0, 1.0, 1.0], &[0.5, 0.0, 1.0, 1.0]) - 1.0 / 3.0).abs() < 1e-9);
    let from = clips::seen_of(Some(
        &json!([{"label": "dog", "box": [0.1, 0.1, 0.2, 0.2], "t": 3.0}, {"label": "x"}]),
    ));
    assert_eq!(from.len(), 1);
}

#[test]
fn a_frames_pdf_is_a_pdf() -> Result<()> {
    let mut jpeg = Vec::new();
    RgbImage::from_pixel(40, 30, Rgb([200, 30, 30]))
        .write_to(
            &mut std::io::Cursor::new(&mut jpeg),
            fusion_images::image::ImageFormat::Jpeg,
        )
        .map_err(|e| fail(e.to_string()))?;
    let page = |c: &str| clips::PdfPage {
        jpeg: jpeg.clone(),
        width: 40,
        height: 30,
        components: 3,
        caption: c.into(),
    };
    let pdf = clips::frames_pdf(&[page("0:00 talk (1).mp4"), page("0:12 é")], "talk");
    let text = String::from_utf8_lossy(&pdf);
    assert!(text.starts_with("%PDF-1.4"));
    assert!(text.trim_end().ends_with("%%EOF"));
    assert!(text.contains("/Count 2") && text.contains("/DCTDecode"));
    assert!(text.contains("(0:00 talk \\(1\\).mp4)"), "brackets escaped");
    assert!(text.contains("(0:12 ?)"), "non-ASCII as ?");
    // the xref points at each object
    let at = text
        .rfind("startxref\n")
        .ok_or_else(|| fail("no startxref"))?
        + "startxref\n".len();
    let xref: usize = text[at..]
        .lines()
        .next()
        .unwrap_or("")
        .parse()
        .map_err(|_| fail("bad startxref"))?;
    assert!(
        pdf[xref..].starts_with(b"xref"),
        "startxref is a byte offset"
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn video_nodes_over_a_real_video() -> Result<()> {
    let Some(ff) = ffmpeg() else {
        eprintln!("no ffmpeg here: skipped");
        return Ok(());
    };
    let d = dir("atoms-video")?;
    let (_home, api) = fixture(&d)?;
    let env = env_for(&api, &d);
    let cuts = d.0.join("cuts.mp4");
    make_video(
        &ff,
        &cuts,
        &[("color=c=red", 4), ("testsrc2", 4), ("color=c=blue", 4)],
    )?;
    let r = video(&cuts);

    // frames: one every 2 s, nothing dropped (the red card's four look alike: keyframes would keep one)
    let out = run_step(
        &clips::Frames::new(),
        &env,
        &r,
        json!({"every_s": 2, "max_px": 160}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let n = out.values["frames"].as_array().map_or(0, Vec::len);
    assert_eq!(n, 6, "{:?}", out.values);
    assert!(
        out.derivatives
            .iter()
            .all(|x| x.kind == "keyframe" && x.file.as_ref().is_some_and(|f| f.is_file()))
    );

    // cuts: at 4 s and 8 s, three shots
    let out = run_step(
        &clips::Cuts::new(),
        &env,
        &r,
        json!({}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let starts: Vec<f64> = out.values["scenes"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|s| s["start"].as_f64())
        .map(|t| (t * 10.0).round() / 10.0)
        .collect();
    assert_eq!(starts, vec![0.0, 4.0, 8.0], "{:?}", out.values);
    assert_eq!(out.values["facts"]["shots"], json!(3));
    assert_eq!(
        out.values["scenes"][2]["end"].as_f64().map(f64::round),
        Some(12.0)
    );

    // motion: the cuts are events; the coloured cards are still
    let out = run_step(
        &clips::Motion::new(),
        &env,
        &r,
        json!({"fps": 2, "min_still_s": 2}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let events = out.values["events"]["spans"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert!(!events.is_empty(), "{:?}", out.values["facts"]);
    let near = |t: f64| {
        events.iter().any(|e| {
            e[0].as_f64().is_some_and(|a| a - 0.6 <= t)
                && e[1].as_f64().is_some_and(|b| b + 0.6 >= t)
        })
    };
    assert!(near(4.0) && near(8.0), "{events:?}");
    let still = out.values["still"]["spans"].as_array().map_or(0, Vec::len);
    assert!(still >= 2, "{:?}", out.values["still"]);

    // a clip from 4 to 8, exact: about 4 s
    let out = run_step(
        &clips::Clip::new(),
        &env,
        &r,
        json!({"start": 4, "end": 8, "exact": true}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let clip = out.derivatives[0]
        .file
        .clone()
        .ok_or_else(|| fail("no clip file"))?;
    let probe = Command::new(&ff)
        .args(["-hide_banner", "-i"])
        .arg(&clip)
        .output()
        .map_err(os)?;
    let said = String::from_utf8_lossy(&probe.stderr);
    let secs = clips::duration_said(&said).ok_or_else(|| fail(format!("no duration: {said}")))?;
    assert!((secs - 4.0).abs() < 0.5, "{secs}");
    assert_eq!(out.values["clip"]["derivative"]["kind"], json!("clip"));
    let bad = run_step(
        &clips::Clip::new(),
        &env,
        &r,
        json!({"start": 5, "end": 2}),
        Values::new(),
        &Kept::default(),
    )
    .await;
    assert_eq!(bad.err().map(|e| e.kind), Some("params".into()));

    // a summary of the three shots, 1 s each
    let scenes = Values::from([(
        "scenes".to_string(),
        json!([{"start": 0.0, "end": 4.0}, {"start": 4.0, "end": 8.0}, {"start": 8.0}]),
    )]);
    let out = run_step(
        &clips::Summary::new(),
        &env,
        &r,
        json!({"each_s": 1}),
        scenes,
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let reel = out.derivatives[0]
        .file
        .clone()
        .ok_or_else(|| fail("no reel"))?;
    let probe = Command::new(&ff)
        .args(["-hide_banner", "-i"])
        .arg(&reel)
        .output()
        .map_err(os)?;
    let secs = clips::duration_said(&String::from_utf8_lossy(&probe.stderr)).unwrap_or(0.0);
    assert!((secs - 3.0).abs() < 0.6, "{secs}");
    assert_eq!(out.values["facts"]["summary"]["parts"], json!(3));
    let none = run_step(
        &clips::Summary::new(),
        &env,
        &r,
        json!({}),
        Values::new(),
        &Kept::default(),
    )
    .await;
    assert_eq!(none.err().map(|e| e.kind), Some("no input".into()));

    // no picture: said plainly
    let wav = d.0.join("tone.wav");
    let st = Command::new(&ff)
        .args([
            "-nostdin",
            "-loglevel",
            "error",
            "-y",
            "-f",
            "lavfi",
            "-i",
            "sine=duration=1",
        ])
        .arg(&wav)
        .status()
        .map_err(os)?;
    assert!(st.success());
    let e = clips::run_ffmpeg(
        &ff,
        &clips::motion_args(&wav, 2.0),
        &CancellationToken::new(),
    )
    .err();
    assert_eq!(e.map(|e| e.kind), Some("no video".into()));
    Ok(())
}

// ------------------------------------------------------------------------------------------------ pictures

/// A 120x80 picture: a red left half, a blue right half, a white square in the middle of the red.
fn two_halves(path: &Path) -> Result<()> {
    let img = RgbImage::from_fn(120, 80, |x, y| {
        if (20..40).contains(&x) && (30..50).contains(&y) {
            Rgb([255, 255, 255])
        } else if x < 60 {
            Rgb([220, 20, 20])
        } else {
            Rgb([20, 20, 220])
        }
    });
    img.save(path).map_err(|e| fail(e.to_string()))
}

#[test]
fn boxes_segments_corners_by_hand() {
    let mut img = RgbImage::from_pixel(20, 10, Rgb([0, 0, 0]));
    picture_ops::draw_boxes(&mut img, &[("cup".into(), [0.25, 0.2, 0.5, 0.6])], 1);
    let c = picture_ops::label_colour("cup");
    assert_eq!(*img.get_pixel(5, 2), c, "the top-left corner");
    assert_eq!(*img.get_pixel(15, 8), c, "the bottom-right corner");
    assert_eq!(*img.get_pixel(10, 5), Rgb([0, 0, 0]), "inside left alone");
    assert_eq!(
        picture_ops::label_colour("cup"),
        picture_ops::label_colour("cup")
    );
    assert_eq!(picture_ops::fit(4000, 3000, 1000), (1000, 750));
    assert_eq!(picture_ops::fit(100, 50, 1000), (100, 50), "never larger");
    let b = picture_ops::boxes_of(Some(
        &json!({"items": [{"text": "hi", "box": [0, 0, 1, 1]}, {"box": [1]}]}),
    ));
    assert_eq!(b, vec![("found".to_string(), [0.0, 0.0, 1.0, 1.0])]);

    // two flat halves: the regions don't cross the edge, and their colours are the halves'
    let img = RgbImage::from_fn(60, 40, |x, _| {
        if x < 30 {
            Rgb([200, 0, 0])
        } else {
            Rgb([0, 0, 200])
        }
    });
    let (labels, regions) = picture_ops::slic(&img, 12, 10.0, 10);
    assert_eq!(labels.len(), 60 * 40);
    assert!(
        regions.len() >= 2 && regions.len() <= 30,
        "{}",
        regions.len()
    );
    for r in &regions {
        assert!(r.rgb == [200, 0, 0] || r.rgb == [0, 0, 200], "{r:?}");
    }
    let total: usize = regions.iter().map(|r| r.pixels).sum();
    assert_eq!(total, 60 * 40);

    // a white square on black has its four corners
    let g = fusion_images::image::GrayImage::from_fn(40, 40, |x, y| {
        fusion_images::image::Luma([if (10..30).contains(&x) && (10..30).contains(&y) {
            255
        } else {
            0
        }])
    });
    let found = picture_ops::harris(&g, 0.04, 0.01, 5, 100);
    assert_eq!(found.len(), 4, "{found:?}");
    for (x, y, _) in found {
        assert!(
            [9, 10, 11, 28, 29, 30].contains(&x) && [9, 10, 11, 28, 29, 30].contains(&y),
            "{x},{y}"
        );
    }
    assert!(
        picture_ops::harris(
            &fusion_images::image::GrayImage::new(40, 40),
            0.04,
            0.01,
            5,
            100
        )
        .is_empty()
    );
    assert_eq!(
        picture_ops::lab([255, 255, 255]).map(|v| v.round()),
        [100.0, 0.0, 0.0]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn picture_nodes_as_steps() -> Result<()> {
    let d = dir("atoms-pictures")?;
    let (_home, api) = fixture(&d)?;
    let env = env_for(&api, &d);
    let png = d.0.join("halves.png");
    two_halves(&png)?;
    let r = ResourceView {
        id: 1,
        kind: "image".into(),
        path: Some(png.to_string_lossy().into_owned()),
        ..ResourceView::default()
    };

    let dets = Values::from([(
        "detections".to_string(),
        json!([{"label": "square", "box": [0.1, 0.3, 0.3, 0.3]}]),
    )]);
    let out = run_step(
        &picture_ops::Boxes::new(),
        &env,
        &r,
        json!({}),
        dets,
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let boxed = out.derivatives[0]
        .file
        .clone()
        .ok_or_else(|| fail("no boxed picture"))?;
    let img = fusion_images::image::open(&boxed)
        .map_err(|e| fail(e.to_string()))?
        .to_rgb8();
    assert_eq!((img.width(), img.height()), (120, 80));
    assert_eq!(out.values["image"]["derivative"]["kind"], json!("boxed"));

    let out = run_step(
        &picture_ops::Resize::new(),
        &env,
        &r,
        json!({"max_px": 60, "format": "png"}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.derivatives[0].data,
        Some(json!({"width": 60, "height": 40}))
    );
    assert_eq!(out.derivatives[0].mime.as_deref(), Some("image/png"));

    let out = run_step(
        &picture_ops::Segments::new(),
        &env,
        &r,
        json!({"regions": 24}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let n = out.values["facts"]["segments"].as_u64().unwrap_or(0);
    assert!((3..=60).contains(&n), "{n}");
    let shares: f64 = out.values["detections"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|i| i["share"].as_f64())
        .sum();
    assert!((shares - 1.0).abs() < 0.01, "{shares}");

    let out = run_step(
        &picture_ops::Corners::new(),
        &env,
        &r,
        json!({}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert!(
        out.values["facts"]["corners"].as_u64().unwrap_or(0) >= 4,
        "{:?}",
        out.values
    );
    Ok(())
}

// ------------------------------------------------------------------------------------------------ sound

fn tone(freq: f64, secs: f64, sr: u32) -> Vec<f32> {
    (0..(secs * f64::from(sr)) as usize)
        .map(|i| {
            (0.5 * (2.0 * std::f64::consts::PI * freq * i as f64 / f64::from(sr)).sin()) as f32
        })
        .collect()
}

#[test]
fn sound_features_of_a_tone_and_a_beat() {
    let f = sound::sound_features(&tone(440.0, 3.0, 16_000), 16_000);
    assert!((f.seconds - 3.0).abs() < 1e-6);
    assert!((f.centroid - 440.0).abs() < 40.0, "{}", f.centroid);
    assert!((f.rms - 0.5 / 2f64.sqrt()).abs() < 0.02, "{}", f.rms);
    assert!(f.flatness < 0.1, "a tone is not noise: {}", f.flatness);
    let a = sound::PITCHES.iter().position(|p| *p == "A").unwrap_or(0);
    assert_eq!(f.chroma[a], 1.0, "{:?}", f.chroma);
    assert_eq!(f.json()["strongest_pitch"], json!("A"));

    // clicks twice a second: 120 beats a minute
    let sr = 16_000u32;
    let mut beat = vec![0.0f32; sr as usize * 8];
    for k in 0..16 {
        let at = k * sr as usize / 2;
        for (i, s) in beat.iter_mut().skip(at).take(200).enumerate() {
            *s = if i % 2 == 0 { 0.9 } else { -0.9 };
        }
    }
    let f = sound::sound_features(&beat, sr);
    let bpm = f.tempo.unwrap_or(0.0);
    assert!((bpm - 120.0).abs() < 4.0, "{bpm}");
    assert_eq!(
        sound::sound_features(&vec![0.0; 16_000], 16_000).tempo,
        None,
        "silence has no tempo"
    );
}

#[test]
fn speakers_go_on_lines() {
    let turns = sound::turns_of(Some(&json!({"turns": [
        {"t0": 0.0, "t1": 4.0, "speaker": "S1"},
        {"t0": 4.0, "t1": 9.0, "speaker": "S2"},
        {"t0": 9.0, "t1": 10.0, "speaker": "S1"}
    ]})));
    assert_eq!(turns.len(), 3);
    let t = json!({"language": "en", "lines": [
        {"t0": 0.5, "t1": 3.0, "text": "hello"},
        {"t0": 3.5, "t1": 8.0, "text": "mostly two"},
        {"t0": 10.4, "t1": 11.0, "text": "just after"},
        {"t0": 30.0, "t1": 31.0, "text": "nobody near"}
    ]});
    let (out, n) = sound::with_speakers(&t, &turns, 1.0);
    let who: Vec<Value> = out["lines"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|l| l["speaker"].clone())
        .collect();
    assert_eq!(
        who,
        vec![json!("S1"), json!("S2"), json!("S1"), Value::Null]
    );
    assert_eq!(n, 3);
    assert_eq!(out["language"], json!("en"));
}

// ------------------------------------------------------------------------------------------------ text

#[test]
fn keywords_links_clean() {
    let text = "Compatibility of systems of linear constraints over the set of natural numbers. Criteria of \
                compatibility of a system of linear Diophantine equations are considered.";
    let k = words::keywords(text, 5, 4);
    let names: Vec<&str> = k.iter().map(|(p, _)| p.as_str()).collect();
    assert_eq!(names[0], "linear diophantine equations", "{k:?}");
    assert!(names.contains(&"linear constraints"), "{k:?}");
    assert!(k.windows(2).all(|w| w[0].1 >= w[1].1));

    let f = words::links(
        "See https://example.com/a?b=1, (www.fusion.dev) or mail Ann.Lee@Example.ORG. Not a@b, not http://x.",
    );
    assert_eq!(
        f.urls,
        vec!["https://example.com/a?b=1", "https://www.fusion.dev"]
    );
    assert_eq!(f.emails, vec!["Ann.Lee@example.org"]);
    assert_eq!(f.domains, vec!["example.com", "fusion.dev", "example.org"]);

    let ocr = "The  meeting  went  well , l'm  told.\nWe  dis-\ncussed the\nbudget and the\nplan.\n\nNext Steps\nShip it .";
    assert_eq!(
        words::clean(ocr),
        "The meeting went well, I'm told.\nWe discussed the budget and the plan.\n\nNext Steps\nShip it."
    );
}

#[test]
fn sentiment_from_words() {
    let good = words::sentence_feeling("The food was good.");
    let not_good = words::sentence_feeling("The food was not good.");
    let very_good = words::sentence_feeling("The food was very good!");
    assert!(
        good.compound > 0.3 && good.label() == "positive",
        "{good:?}"
    );
    assert!(
        not_good.compound < 0.0 && not_good.label() == "negative",
        "{not_good:?}"
    );
    assert!(
        very_good.compound > good.compound,
        "{very_good:?} vs {good:?}"
    );
    let but = words::sentence_feeling("The service was bad but the food was great.");
    assert!(but.compound > 0.0, "after but weighs more: {but:?}");
    let caps = words::sentence_feeling("The food was GOOD.");
    assert!(caps.compound > good.compound, "{caps:?}");
    assert_eq!(
        words::sentence_feeling("The meeting is at noon.").label(),
        "neutral"
    );
    let (all, each) = words::text_feeling("I love it. I hate the wait.\nIt is fine");
    assert_eq!(each.len(), 3);
    assert!(all.compound.abs() <= 1.0);
    assert_eq!(
        words::sentences("Hi! Who? 12. ok"),
        vec!["Hi!", "Who?", "ok"]
    );
}

#[test]
fn entities_from_an_answer() {
    let v = json!({"entities": [
        {"name": " Ada Lovelace ", "type": "person"},
        {"name": "ada lovelace", "type": "person"},
        {"name": "London", "type": "place"},
        {"name": "Thing", "type": "weird"},
        {"name": "", "type": "person"}
    ]});
    assert_eq!(
        words::parse_entities(&v),
        vec![
            ("Ada Lovelace".into(), "person".into()),
            ("London".into(), "place".into()),
            ("Thing".into(), "other".into())
        ]
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn text_nodes_read_their_input() -> Result<()> {
    let d = dir("atoms-text")?;
    let (_home, api) = fixture(&d)?;
    let env = env_for(&api, &d);
    let r = ResourceView {
        id: 1,
        kind: "document".into(),
        ..ResourceView::default()
    };
    let text = Values::from([(
        "text".to_string(),
        json!(
            "Contact sales@acme.example or visit https://acme.example today. Great product, wonderful support!"
        ),
    )]);
    let out = run_step(
        &words::Links::new(),
        &env,
        &r,
        json!({}),
        text.clone(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["emails"], json!(["sales@acme.example"]));
    assert_eq!(out.texts[0].kind, "link");
    let out = run_step(
        &words::Sentiment::new(),
        &env,
        &r,
        json!({}),
        text.clone(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.values["sentiment"]["label"],
        json!("positive"),
        "{:?}",
        out.values
    );
    let out = run_step(
        &words::Keywords::new(),
        &env,
        &r,
        json!({"n": 3}),
        text,
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["keywords"].as_array().map_or(0, Vec::len), 3);
    Ok(())
}

// ------------------------------------------------------------------------------------------------ export

#[test]
fn xml_coco_and_yolo() -> Result<()> {
    let xml = export::to_xml(
        &json!({"title": "a <b> & c", "2nd": [1, {"x": null}], "ok": true}),
        7,
    );
    assert_eq!(
        xml,
        "<?xml version=\"1.0\" encoding=\"UTF-8\"?>\n<fusion resource=\"7\">\n  <title>a &lt;b&gt; &amp; c</title>\n  \
         <_2nd>\n    <item>1</item>\n    <item>\n      <x/>\n    </item>\n  </_2nd>\n  <ok>true</ok>\n</fusion>\n"
    );
    assert_eq!(export::xml_name("xmlish"), "_xmlish");
    assert_eq!(export::safe_name("../../etc/passwd"), "_.._etc_passwd");
    assert_eq!(export::safe_name(""), "export");

    let d = dir("atoms-export")?;
    let pic = d.0.join("p.png");
    two_halves(&pic)?;
    let list = vec![export::Labelled {
        file: pic.clone(),
        name: "t-000001.000.png".into(),
        width: 120,
        height: 80,
        boxes: vec![
            ("square".into(), [0.1, 0.25, 0.5, 0.5]),
            ("cup".into(), [0.0, 0.0, 0.25, 0.5]),
        ],
    }];
    let c = export::coco(&list);
    assert_eq!(
        c["categories"],
        json!([{"id": 1, "name": "cup"}, {"id": 2, "name": "square"}])
    );
    assert_eq!(c["annotations"][0]["bbox"], json!([12.0, 20.0, 60.0, 40.0]));
    assert_eq!(c["annotations"][0]["category_id"], json!(2));
    assert_eq!(
        export::yolo_lines(&list[0], &export::classes(&list)),
        "1 0.350000 0.500000 0.500000 0.500000\n0 0.125000 0.250000 0.250000 0.500000\n"
    );
    let out = d.0.join("set");
    export::write_boxes(&out, &list, true).map_err(fail)?;
    assert!(out.join("images/t-000001.000.png").is_file());
    assert_eq!(
        std::fs::read_to_string(out.join("classes.txt")).map_err(os)?,
        "cup\nsquare\n"
    );
    assert!(out.join("labels/t-000001.000.txt").is_file());
    export::write_boxes(&d.0.join("coco"), &list, false).map_err(fail)?;
    assert!(d.0.join("coco/annotations.json").is_file());
    Ok(())
}
