//! Pose, gaze, cut-outs and sound tags on the real models (ADR-088), when a folder already holds them and the test
//! pictures (`FUSION_BODY_DIR`: the models under their `models.rs` file names, `football-match.jpg`, `cats.jpg` and
//! `dog_barking.wav` from transformers.js' samples). Skipped otherwise, so CI downloads nothing. Its own process:
//! the picture model runner is registered once per process.

use std::path::PathBuf;

fn dir() -> Option<PathBuf> {
    std::env::var_os("FUSION_BODY_DIR").map(PathBuf::from)
}

fn runner() {
    fusion_images::infer::set_runner(Box::new(|id, inputs| {
        let named = inputs
            .into_iter()
            .map(|t| (t.name, t.shape, t.data))
            .collect();
        fusion_ml::vision::run(id, named)
            .map(|out| {
                out.into_iter()
                    .map(|(name, shape, data)| fusion_images::infer::Tensor { name, shape, data })
                    .collect()
            })
            .map_err(|e| e.0)
    }));
}

#[test]
fn poses_gazes_and_cut_outs_on_real_pictures() {
    let Some(dir) = dir() else {
        return;
    };
    fusion_ml::vision::set_models_dir(dir.clone());
    runner();
    let img = fusion_images::decode::first(&dir.join("football-match.jpg"), None).unwrap();
    let bodies = fusion_images::pose::detect(&img, 0.5, 10).unwrap();
    assert!(!bodies.is_empty(), "no one posed");
    for b in &bodies {
        // most of a standing player's points are seen, and they lie in (or near) the player's box
        assert!(b.seen() >= 10, "{b:?}");
        let inside = b
            .points
            .iter()
            .filter(|p| p.2 >= 0.3)
            .filter(|p| {
                p.0 >= b.x - 0.25 * b.width
                    && p.0 <= b.x + 1.25 * b.width
                    && p.1 >= b.y - 0.25 * b.height
                    && p.1 <= b.y + 1.25 * b.height
            })
            .count();
        assert!(inside * 10 >= b.seen() * 9, "{b:?}");
        // the head is above the ankles
        let (nose, ankle) = (b.points[0], b.points[15]);
        if nose.2 > 0.3 && ankle.2 > 0.3 {
            assert!(nose.1 < ankle.1, "{b:?}");
        }
    }
    eprintln!("{} people posed", bodies.len());
    let looks = fusion_images::gaze::detect(&img, 20).unwrap();
    eprintln!(
        "gaze: {:?}",
        looks
            .iter()
            .map(|l| (l.label(), l.yaw.round(), l.pitch.round(), l.at))
            .collect::<Vec<_>>()
    );
    for l in &looks {
        assert!(l.yaw.abs() <= 180.0 && l.pitch.abs() <= 180.0);
    }
    // two cats, a point on each: two masks, each a good share of the picture, on its own side
    let cats = fusion_images::decode::first(&dir.join("cats.jpg"), None).unwrap();
    let (w, h) = (cats.width() as f32, cats.height() as f32);
    let prompts = [
        fusion_images::masks::Prompt {
            label: "left cat".into(),
            x: w * 0.25,
            y: h * 0.5,
            within: None,
        },
        fusion_images::masks::Prompt {
            label: "right cat".into(),
            x: w * 0.75,
            y: h * 0.5,
            within: None,
        },
    ];
    let masks = fusion_images::masks::segment(&cats, &prompts).unwrap();
    assert_eq!(masks.len(), 2);
    assert!(
        masks.iter().all(|m| m.area > 0.08 && m.area < 0.4),
        "{:?}",
        masks.iter().map(|m| m.area).collect::<Vec<_>>()
    );
    assert!(masks[0].bbox[0] + masks[0].bbox[2] < 0.6 && masks[1].bbox[0] > 0.4);
    // the run lengths come back as the mask
    let on = masks[0].decode().iter().filter(|v| **v).count() as f32;
    let (mw, mh) = masks[0].size;
    assert!((on / (mw * mh) as f32 - masks[0].area).abs() < 1e-4);
}

#[test]
fn a_dog_barking_is_tagged_as_one() {
    let Some(dir) = dir() else {
        return;
    };
    fusion_ml::vision::set_models_dir(dir.clone());
    let Ok(bytes) = std::fs::read(dir.join("dog_barking.wav")) else {
        return;
    };
    let pcm: Vec<f32> = bytes[44..]
        .as_chunks::<2>()
        .0
        .iter()
        .map(|c| f32::from(i16::from_le_bytes(*c)) / 32768.0)
        .collect();
    // as sound.embed hears it: 16 kHz (audio.decode's), resampled to 48 kHz
    let x16 = fusion_audio::resample::resample(&pcm, 44_100, 16_000).unwrap();
    let x = fusion_audio::resample::resample(&x16, 16_000, 48_000).unwrap();
    let v = fusion_ml::clap::embed_audio(&x).unwrap();
    let tv = fusion_steps::sounds::tag_vectors_for_tests().unwrap();
    let tags = fusion_steps::sounds::tags(&v, &tv);
    eprintln!("{tags:?}");
    assert_eq!(tags.first().map(|t| t.0), Some("dog barking"));
    // silence: nothing loud is tagged
    let silence = vec![0.0f32; 480_000];
    let quiet = fusion_ml::clap::embed_audio(&silence).unwrap();
    assert_eq!(
        fusion_steps::sounds::tags_heard(&silence, &quiet, &tv),
        vec![("quiet", 1.0)]
    );
    // the fixture's recordings are beeps (made for the tests): beeps, never a dog
    for name in [
        "2023-11-11 Budget review.wav",
        "2024-03-02 Launch planning.wav",
    ] {
        let path = std::path::Path::new(env!("CARGO_MANIFEST_DIR"))
            .join("../fixture/media")
            .join(name);
        let (x, sr) = fusion_pipeline::work::read_mono(&path).unwrap();
        let x = fusion_audio::resample::resample(&x, sr, 48_000).unwrap();
        for piece in x.chunks(480_000).filter(|c| c.len() > 48_000) {
            let v = fusion_ml::clap::embed_audio(piece).unwrap();
            let got = fusion_steps::sounds::tags_heard(piece, &v, &tv);
            assert_eq!(got.first().map(|t| t.0), Some("beep"), "{name}: {got:?}");
        }
    }
    // a man speaking (transformers.js' jfk.wav, when it's there): speech
    if let Ok((x, sr)) = fusion_pipeline::work::read_mono(&dir.join("jfk.wav")) {
        let x = fusion_audio::resample::resample(&x, sr, 48_000).unwrap();
        let v = fusion_ml::clap::embed_audio(&x[..x.len().min(480_000)]).unwrap();
        let got = fusion_steps::sounds::tags_heard(&x, &v, &tv);
        assert_eq!(got.first().map(|t| t.0), Some("speech"), "{got:?}");
        // the same voice from a 16 kHz file sits nearest "call to prayer" (0.21): never tagged as that
        let x = fusion_audio::resample::resample(&x, 48_000, 16_000).unwrap();
        let x = fusion_audio::resample::resample(&x, 16_000, 48_000).unwrap();
        let v = fusion_ml::clap::embed_audio(&x[..x.len().min(480_000)]).unwrap();
        let got = fusion_steps::sounds::tags_heard(&x, &v, &tv);
        assert!(got.iter().all(|t| t.0 == "speech"), "{got:?}");
    }
}
