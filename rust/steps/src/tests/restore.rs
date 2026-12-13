//! Restoring and upscaling (ADR-059): the nodes' params, the keyframes' outputs, and the sound's repair chain on a
//! made-up recording through the real ffmpeg (skipped where there is none). The models' own work is tested in
//! fusion-images (`enhance`) with stand-ins and in fusion-ml on the real files.

use std::path::PathBuf;
use std::process::Command;

use fusion_config::Result;
use serde_json::json;

use super::{dir, fail};
use crate::restore::{face_params, restore_file, upscale_params, upscaled_frames};
use crate::vision::Picture;

#[test]
fn params_are_checked_with_defaults_filled_in() -> Result<()> {
    let u = upscale_params(&json!({})).map_err(|e| fail(e.message))?;
    assert_eq!((u.scale, u.tile, u.max_side), (4, 192, 8192));
    assert_eq!(
        upscale_params(&json!({"scale": 2}))
            .map_err(|e| fail(e.message))?
            .scale,
        2
    );
    for bad in [
        json!({"scale": 3}),
        json!({"tile": 8}),
        json!({"max_side": 10}),
    ] {
        assert!(upscale_params(&bad).is_err(), "{bad}");
    }
    let f = face_params(&json!({})).map_err(|e| fail(e.message))?;
    assert_eq!(f.restore.model, fusion_images::enhance::GFPGAN);
    assert_eq!((f.restore.strength, f.max_faces), (1.0, 20));
    let cf = face_params(&json!({"model": "codeformer", "fidelity": 0.7}))
        .map_err(|e| fail(e.message))?;
    assert_eq!(cf.restore.model, fusion_images::enhance::CODEFORMER);
    assert!((cf.restore.fidelity - 0.7).abs() < 1e-6);
    for bad in [
        json!({"model": "gpen"}),
        json!({"strength": 2}),
        json!({"max_faces": 0}),
    ] {
        assert!(face_params(&bad).is_err(), "{bad}");
    }
    Ok(())
}

#[test]
fn upscaled_keyframes_sit_under_their_keyframes_at_their_times() {
    let made = vec![
        (
            Picture {
                key: "t=000001.000".into(),
                t: Some(1.0),
                file: PathBuf::from("a.jpg"),
                keyframe: true,
            },
            PathBuf::from("up-a.jpg"),
            "image/jpeg",
            (640, 360),
        ),
        (
            Picture {
                key: "t=000011.000".into(),
                t: Some(11.0),
                file: PathBuf::from("b.jpg"),
                keyframe: true,
            },
            PathBuf::from("up-b.jpg"),
            "image/jpeg",
            (640, 360),
        ),
    ];
    let out = upscaled_frames(made, 2);
    assert_eq!(out.derivatives.len(), 2);
    let d = &out.derivatives[1];
    assert_eq!(
        (d.kind.as_str(), d.key.as_str(), d.t0),
        ("upscaled", "t=000011.000", Some(11.0))
    );
    assert_eq!(d.parent.as_deref(), Some("keyframe:t=000011.000"));
    assert_eq!(
        out.facts[0].data,
        json!({"upscaled": {"scale": 2, "frames": 2}})
    );
}

/// A made-up recording: a 440 Hz tone with a 50 Hz hum and hard clipping, 3 seconds at 16 kHz.
fn recording(ffmpeg: &str, to: &std::path::Path) -> bool {
    Command::new(ffmpeg)
        .args(["-nostdin", "-v", "error", "-y", "-f", "lavfi", "-i"])
        .arg("aevalsrc=min(0.6\\,max(-0.6\\,0.9*sin(2*PI*440*t)+0.2*sin(2*PI*50*t))):s=16000:d=3")
        .arg(to)
        .status()
        .is_ok_and(|s| s.success())
}

#[test]
fn a_recording_is_repaired_into_a_flac() -> Result<()> {
    let Some(ffmpeg) = fusion_reads::tools::find("ffmpeg", "") else {
        return Ok(());
    };
    let d = dir("restore")?;
    let src = d.0.join("call.wav");
    if !recording(&ffmpeg, &src) {
        return Ok(());
    }
    // named steps: ffmpeg's repairs only (no model to download)
    let out = d.0.join("restored.flac");
    let done = restore_file(
        &ffmpeg,
        &src,
        &d.0,
        &out,
        &json!({"steps": "declip, dehum"}),
    )
    .map_err(|e| fail(e.message))?;
    assert_eq!(done.steps, ["declip", "dehum"]);
    assert_eq!(done.rate, "48000");
    assert!(done.report["quality"].is_object(), "{}", done.report);
    let head = std::fs::read(&out).map_err(super::os)?;
    assert!(head.starts_with(b"fLaC"), "a FLAC");
    // nothing named and loudness off: the chain still makes the listening copy
    let plain = d.0.join("plain.flac");
    let done = restore_file(
        &ffmpeg,
        &src,
        &d.0,
        &plain,
        &json!({"steps": "off", "loudness": false}),
    )
    .map_err(|e| fail(e.message))?;
    assert!(done.steps.is_empty() && plain.is_file());
    // a file with no sound fails for good
    let not = d.0.join("not.wav");
    std::fs::write(&not, b"not a recording").map_err(super::os)?;
    let e = restore_file(&ffmpeg, &not, &d.0, &d.0.join("x.flac"), &json!({})).err();
    assert!(e.is_some_and(|e| e.class == fusion_flow::FailureClass::Permanent));
    Ok(())
}
