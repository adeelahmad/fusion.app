//! `video.keyframes` (P11, SC): the selection, the hash, the near-repeats; then over real videos ffmpeg makes here
//! (colour cards with known cuts, a still picture) and as a step.

use std::path::Path;
use std::process::Command;

use fusion_flow::ResourceView;
use fusion_flow::step::Values;
use serde_json::json;
use tokio_util::sync::CancellationToken;

use super::{Kept, dir, env_for, fail, fixture, run_step};
use crate::video::{Frame, Keyframes, Sampling, dedupe, dhash, extract, frame_key, shown_times};
use fusion_config::Result;

fn ffmpeg() -> Option<String> {
    fusion_reads::tools::find("ffmpeg", "")
}

/// A video from lavfi sources joined end to end (each `(source, seconds)`), 320x240 at 10 fps.
fn make_video(ffmpeg: &str, out: &Path, parts: &[(&str, u32)]) -> Result<()> {
    let mut cmd = Command::new(ffmpeg);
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
    let st = cmd.status().map_err(super::os)?;
    if !st.success() {
        return Err(fail(format!("ffmpeg couldn't make {}", out.display())));
    }
    Ok(())
}

#[test]
fn params_and_select() -> Result<()> {
    let s = Sampling::of_params(&json!({})).map_err(|e| fail(e.to_string()))?;
    assert_eq!(s, Sampling::default());
    assert_eq!(
        s.select(),
        "select='isnan(prev_selected_t)+gte(t-prev_selected_t\\,10)+gt(scene\\,0.3)'"
    );
    let off = Sampling::of_params(&json!({"scene": 0, "every_s": 2.5}))
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        off.select(),
        "select='isnan(prev_selected_t)+gte(t-prev_selected_t\\,2.5)'"
    );
    for bad in [
        json!({"every_s": 0.1}),
        json!({"scene": 1.5}),
        json!({"dedupe": 65}),
        json!({"max_px": 10}),
    ] {
        assert!(Sampling::of_params(&bad).is_err(), "{bad}");
    }
    assert_eq!(frame_key(3.5), "t=000003.500");
    assert_eq!(frame_key(-1.0), "t=000000.000");
    Ok(())
}

#[test]
fn hash_times_and_repeats() -> Result<()> {
    // brighter to the left on every row: every bit set; flat: none
    let falling: Vec<u8> = (0..8)
        .flat_map(|_| (0..9u8).rev().map(|x| x * 20))
        .collect();
    assert_eq!(dhash(&falling), u64::MAX);
    assert_eq!(dhash(&[7u8; 72]), 0);
    assert_eq!(dhash(&[1u8; 10]), 0, "too short: no hash");

    let said = "[Parsed_showinfo_1 @ 0x1] n:   0 pts:      0 pts_time:0       duration: 1\n\
                frame=1 something else pts_time:9\n\
                [Parsed_showinfo_1 @ 0x1] n:   1 pts:  40960 pts_time:4.0     duration: 1\n";
    assert_eq!(shown_times(said), vec![0.0, 4.0]);

    let d = dir("video-dedupe")?;
    let mut frames = Vec::new();
    for (i, h) in [0u64, 1, 0xffff_0000_0000_0000, 3].iter().enumerate() {
        let file = d.0.join(format!("frame-{i}.jpg"));
        std::fs::write(&file, b"x").map_err(super::os)?;
        frames.push(Frame {
            t: i as f64,
            file,
            hash: *h,
            luma: if i == 3 { 200 } else { 10 },
        });
    }
    let kept = dedupe(frames, 2);
    let times: Vec<f64> = kept.iter().map(|f| f.t).collect();
    assert_eq!(
        times,
        vec![0.0, 2.0, 3.0],
        "1 is near 0; 3's hash is too, but it is much brighter (a white screen after a black one)"
    );
    assert!(!d.0.join("frame-1.jpg").exists());
    assert!(d.0.join("frame-0.jpg").exists() && d.0.join("frame-2.jpg").exists());
    Ok(())
}

#[test]
fn cuts_and_a_still_picture() -> Result<()> {
    let Some(ff) = ffmpeg() else {
        eprintln!("no ffmpeg here: skipped");
        return Ok(());
    };
    let d = dir("video-cuts")?;
    // three cards with cuts at 4 s and 8 s; one frame every 30 s at least, so only the start and the cuts
    let cuts = d.0.join("cuts.mp4");
    make_video(
        &ff,
        &cuts,
        &[("color=c=red", 4), ("testsrc2", 4), ("color=c=blue", 4)],
    )?;
    let s = Sampling {
        every_s: 30.0,
        scene: 0.3,
        dedupe: 6,
        max_frames: 0,
        max_px: 160,
    };
    let frames = extract(&ff, &cuts, &d.0.join("a"), &s, &CancellationToken::new())
        .map_err(|e| fail(e.to_string()))?;
    let times: Vec<f64> = frames.iter().map(|f| (f.t * 10.0).round() / 10.0).collect();
    assert!(
        times.len() >= 3 && times[0] == 0.0 && times.contains(&4.0) && times.contains(&8.0),
        "{times:?}"
    );
    for f in &frames {
        let bytes = std::fs::read(&f.file).map_err(super::os)?;
        assert_eq!(&bytes[..2], &[0xff, 0xd8], "a JPEG");
    }

    // a still picture for 20 s, a frame every 5 s: all the same, so one is kept
    let still = d.0.join("still.mp4");
    make_video(&ff, &still, &[("color=c=green", 20)])?;
    let s = Sampling {
        every_s: 5.0,
        ..Sampling::default()
    };
    let frames = extract(&ff, &still, &d.0.join("b"), &s, &CancellationToken::new())
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(frames.len(), 1, "{frames:?}");
    let left = std::fs::read_dir(d.0.join("b")).map_err(super::os)?.count();
    assert_eq!(left, 1, "dropped frames' files are deleted");

    // at most two
    let s = Sampling {
        every_s: 1.0,
        dedupe: 0,
        max_frames: 2,
        ..Sampling::default()
    };
    let frames = extract(&ff, &cuts, &d.0.join("c"), &s, &CancellationToken::new())
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(frames.len(), 2);

    // sound only: said plainly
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
        .map_err(super::os)?;
    assert!(st.success());
    let e = extract(
        &ff,
        &wav,
        &d.0.join("d"),
        &Sampling::default(),
        &CancellationToken::new(),
    )
    .err()
    .ok_or_else(|| fail("a sound file has no frames"))?;
    assert_eq!(e.kind.as_str(), "no video", "{e}");
    Ok(())
}

#[tokio::test(flavor = "multi_thread")]
async fn the_step_keeps_keyframes() -> Result<()> {
    let Some(ff) = ffmpeg() else {
        eprintln!("no ffmpeg here: skipped");
        return Ok(());
    };
    let d = dir("video-step")?;
    let (_home, api) = fixture(&d)?;
    let video = d.0.join("meeting.mp4");
    make_video(&ff, &video, &[("color=c=red", 3), ("color=c=white", 3)])?;
    let env = env_for(&api, &d);
    let r = ResourceView {
        id: 1,
        kind: "video".into(),
        path: Some(video.to_string_lossy().into_owned()),
        ..ResourceView::default()
    };
    let step = Keyframes::for_tests();
    let out = run_step(
        &step,
        &env,
        &r,
        json!({"every_s": 60}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.derivatives.len(), 2, "{:?}", out.derivatives);
    let first = &out.derivatives[0];
    assert_eq!(
        (first.kind.as_str(), first.key.as_str(), first.t0),
        ("keyframe", "t=000000.000", Some(0.0))
    );
    assert!(first.file.as_ref().is_some_and(|f| f.is_file()));
    assert_eq!(first.mime.as_deref(), Some("image/jpeg"));
    let listed = out
        .values
        .get("frames")
        .and_then(|v| v.as_array())
        .map_or(0, Vec::len);
    assert_eq!(listed, 2);

    // bad params are the node's to fix, not a retry
    let e = run_step(
        &step,
        &env,
        &r,
        json!({"every_s": 0.01}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .err()
    .ok_or_else(|| fail("bad params pass"))?;
    assert_eq!(e.kind.as_str(), "params");
    Ok(())
}

// ------------------------------------------------------------------------------------------------ video.scenes

fn shot(t: f64, hash: u64, luma: u8) -> crate::video::Shot {
    crate::video::Shot {
        t,
        key: frame_key(t),
        hash,
        luma,
    }
}

#[test]
fn scenes_cut_where_keyframes_change() {
    use crate::video::{clock, cut_scenes, scene_key, scene_outputs};
    // three looks: 0..20 s, 20..40 s, then a brightness jump at 40 s with the same hash; given out of order
    let a = 0x0f0f_0f0f_0f0f_0f0f;
    let b = !a;
    let shots = vec![
        shot(30.0, b ^ 1, 100),
        shot(0.0, a, 100),
        shot(10.0, a ^ 0b11, 100),
        shot(20.0, b, 100),
        shot(40.0, b, 200),
        shot(41.0, a, 200), // under min_s: joins the scene before it
    ];
    let scenes = cut_scenes(&shots, 20, 2.0);
    assert_eq!(scenes.len(), 3, "{scenes:?}");
    assert_eq!((scenes[0].start, scenes[0].end), (0.0, Some(20.0)));
    assert_eq!(scenes[0].keys, [frame_key(0.0), frame_key(10.0)]);
    assert_eq!((scenes[1].start, scenes[1].end), (20.0, Some(40.0)));
    assert_eq!(
        (scenes[2].start, scenes[2].end, scenes[2].keys.len()),
        (40.0, None, 2)
    );
    assert!(cut_scenes(&[], 20, 2.0).is_empty());
    let out = scene_outputs(&scenes);
    assert_eq!(out.derivatives.len(), 3);
    assert_eq!(out.derivatives[1].key, scene_key(1));
    assert_eq!(
        (out.derivatives[1].t0, out.derivatives[1].t1),
        (Some(20.0), Some(40.0))
    );
    assert_eq!(out.values["facts"], json!({"scenes": 3}));
    assert_eq!(
        (clock(83.4), clock(3725.0)),
        ("1:23".to_string(), "1:02:05".to_string())
    );
}

#[test]
fn keyframe_outputs_sit_at_their_frames() {
    use crate::vision::Picture;
    let p = |t: f64| Picture {
        key: frame_key(t),
        t: Some(t),
        file: std::path::PathBuf::from("k.jpg"),
        keyframe: true,
    };
    // captions: one per keyframe, a repeat kept once, each under its keyframe at its time
    let said = vec![
        (p(0.0), "a man at a desk".to_string(), 320, 240),
        (p(10.0), "a man at a desk".to_string(), 320, 240),
        (p(20.0), "a slide with a chart".to_string(), 320, 240),
    ];
    let out = crate::objects::describe_frames(&said, "blip");
    assert_eq!(out.derivatives.len(), 2);
    assert_eq!(out.derivatives[1].key, frame_key(20.0));
    assert_eq!(out.derivatives[1].t0, Some(20.0));
    assert_eq!(
        out.derivatives[1].parent.as_deref(),
        Some("keyframe:t=000020.000")
    );
    assert_eq!(out.texts[1].t0, Some(20.0));
    assert_eq!(
        out.values["caption"],
        json!("[0:00] a man at a desk\n[0:20] a slide with a chart")
    );
    // objects: the fact is the most of each seen on one keyframe
    let o = |label: &str| fusion_images::objects::Object {
        label: label.to_string(),
        score: 0.9,
        x: 0.0,
        y: 0.0,
        width: 10.0,
        height: 10.0,
    };
    let found = vec![
        (
            p(0.0),
            vec![o("person"), o("person"), o("laptop")],
            320,
            240,
        ),
        (p(10.0), vec![o("person")], 320, 240),
    ];
    let out = crate::objects::detect_frames(&found, "yolox");
    assert_eq!(
        out.values["facts"],
        json!({"objects": {"laptop": 1, "person": 2}})
    );
    let items = out.values["detections"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(items.len(), 4);
    assert_eq!(items[3]["key"], json!(frame_key(10.0)));
    assert!(
        out.derivatives
            .iter()
            .all(|d| d.t0.is_some() && d.parent.is_some())
    );
    // face restore and upscale: which keyframes
    let dets = json!([{"key": "t=000001.000/face=000"}, {"key": "t=000001.000/face=001"}, {"key": "t=000009.000/face=000"}]);
    let keys = crate::restore::frames_with_faces(&dets);
    assert_eq!(keys.len(), 2);
    assert!(keys.contains("t=000009.000"));
    assert!(crate::restore::needs_upscale((640, 360), 720));
    assert!(!crate::restore::needs_upscale((1280, 720), 720));
    assert!(crate::restore::needs_upscale((1920, 1080), 0));
}
