//! The picture nodes (P10) end to end: the built-in `picture-facts` flow run over pictures added to a copy of the
//! fixture's catalogue (a phone photo with EXIF, a GPS fix and a QR code; a three-frame GIF; a damaged "JPEG"), and
//! what lands in the catalogue: EXIF facts, the place named offline, frames in the derived store, colours and codes
//! as results and words, the hash; the damaged file failed for good.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_flow::{ItemFilter, ItemInfo, RunId, RunOptions, Runner, RunnerConfig, Scope};
use fusion_images::image::{Frame, Rgba, RgbaImage, codecs::gif::GifEncoder};
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueOutputs, CatalogueResources};
use pycompat::Py;
use serde_json::Value;

use super::{AppHost, dir, fail, fixture, os};
use crate::{App, builtin, settings};

fn wait_done(runner: &Runner, run: &RunId) -> Result<Vec<ItemInfo>> {
    let end = Instant::now() + Duration::from_secs(60);
    while Instant::now() < end {
        let state = runner.run_info(run).map(|i| i.state).unwrap_or_default();
        if state == "done" || state == "failed" {
            return runner
                .items(run, &ItemFilter::default(), None, 200)
                .map_err(|e| fail(e.to_string()));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    Err(fail("timed out waiting for the pictures' run"))
}

fn added(st: &fusion_catalogue::Store, path: &std::path::Path) -> Result<i64> {
    let got = fusion_resources::model::find_path(st, &path.to_string_lossy(), true)?;
    let r = pycompat::to_json(&got);
    r["ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('x'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail(format!("not added: {r}")))
}

fn facts_of(st: &fusion_catalogue::Store, id: i64, producer: &str) -> Result<Value> {
    let v = fusion_reads::db::scalar(
        st,
        "SELECT data FROM resource_facts WHERE resource_id = ? AND producer LIKE ?",
        &[Py::Int(id.into()), Py::Str(format!("{producer}@%"))],
    )?;
    Ok(serde_json::from_str(&v.to_str()).unwrap_or(Value::Null))
}

fn texts_of(st: &fusion_catalogue::Store, id: i64) -> Result<String> {
    Ok(fusion_reads::db::scalar(
        st,
        "SELECT group_concat(text, ' | ') FROM resource_text WHERE resource_id = ?",
        &[Py::Int(id.into())],
    )?
    .to_str())
}

fn derivatives_of(
    st: &fusion_catalogue::Store,
    id: i64,
    kind: &str,
) -> Result<Vec<(String, String, String)>> {
    let rows = fusion_reads::db::all(
        st,
        "SELECT key, COALESCE(file, '') AS file, COALESCE(data, '') AS data FROM derivatives \
         WHERE resource_id = ? AND kind = ? ORDER BY key",
        &[Py::Int(id.into()), Py::Str(kind.into())],
    )?;
    Ok(rows
        .iter()
        .map(|r| {
            (
                fusion_reads::db::at(r, "key").to_str(),
                fusion_reads::db::at(r, "file").to_str(),
                fusion_reads::db::at(r, "data").to_str(),
            )
        })
        .collect())
}

#[test]
fn the_pictures_flow_end_to_end() -> Result<()> {
    let d = dir("images")?;
    let (home, api) = fixture(&d)?;
    let pics = d.0.join("pictures");
    std::fs::create_dir_all(&pics).map_err(os)?;
    let photo = pics.join("IMG_0001.jpg");
    std::fs::write(&photo, fusion_images::fixtures::photo_jpeg()).map_err(os)?;
    let gif = pics.join("wave.gif");
    {
        let mut enc = GifEncoder::new(std::fs::File::create(&gif).map_err(os)?);
        for c in [[30u8, 90, 220], [30, 150, 50], [250, 220, 30]] {
            let buf = RgbaImage::from_pixel(32, 24, Rgba([c[0], c[1], c[2], 255]));
            enc.encode_frame(Frame::new(buf))
                .map_err(|e| fail(e.to_string()))?;
        }
    }
    let broken = pics.join("broken.jpg");
    std::fs::write(&broken, b"\xff\xd8\xff\xe0 this was a photo once").map_err(os)?;

    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let st = engine::open(&api.db_path())?;
    let ids = [added(&st, &photo)?, added(&st, &gif)?, added(&st, &broken)?];
    let store = Arc::new(CatalogueOutputs::new(
        st.clone(),
        DerivedStore::for_home(&home, &api.env),
        settings::made_store(&home, &api.env),
    ));
    let resources = Arc::new(CatalogueResources::new(st.clone()));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store,
        resources,
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.lanes = settings::load(&home).classes;
    cfg.commit_ms = 20;
    let runner = Runner::start(
        cfg,
        crate::catalog().map_err(|p| fail(format!("{p:?}")))?,
        Arc::new(AppHost(App::bare(api.clone()))),
    )
    .map_err(fail)?;
    for f in builtin::flows().map_err(|p| fail(format!("{p:?}")))? {
        runner.put_flow(f).map_err(|p| fail(format!("{p:?}")))?;
    }
    let run = runner
        .start_run(
            builtin::PICTURE_FACTS,
            Scope::Ids { ids: ids.to_vec() },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    let state = |rid: i64, node: &str| {
        items
            .iter()
            .find(|i| i.resource == rid && i.node == node)
            .map(|i| i.state.clone())
            .unwrap_or_default()
    };
    let [photo_id, gif_id, broken_id] = ids;
    for node in ["meta", "place", "decode", "colors", "codes", "phash"] {
        assert_eq!(state(photo_id, node), "done", "{node}: {items:?}");
        assert_eq!(state(gif_id, node), "done", "{node}: {items:?}");
    }
    // the damaged file: no picture in it, failed for good (its EXIF read found nothing; nothing after decode ran)
    assert_eq!(state(broken_id, "decode"), "failed", "{items:?}");
    assert_eq!(state(broken_id, "colors"), "", "{items:?}");

    // the photo: EXIF, the place named offline, no copy of a plain JPEG, its colour and QR code as results and words
    let exif = facts_of(&st, photo_id, "image.meta")?;
    assert_eq!(
        (exif["camera_model"].as_str(), exif["taken"].as_str()),
        (Some("iPhone 15 Pro"), Some("2026-11-02T09:15:30+11:00"))
    );
    assert_eq!(exif["width"], 800);
    let place = facts_of(&st, photo_id, "meta.place")?;
    assert_eq!(place["country_code"], "AU", "{place}");
    assert!(
        place["place"]
            .as_str()
            .is_some_and(|p| p.ends_with("Australia")),
        "{place}"
    );
    assert!(
        derivatives_of(&st, photo_id, "image")?.is_empty(),
        "a JPEG isn't copied"
    );
    let colors = derivatives_of(&st, photo_id, "colors")?;
    assert!(colors[0].2.contains("\"label\":\"red\""), "{colors:?}");
    let codes = derivatives_of(&st, photo_id, "codes")?;
    assert!(
        codes[0].2.contains("https://example.org/fusion") && codes[0].2.contains("\"box\""),
        "{codes:?}"
    );
    let words = texts_of(&st, photo_id)?;
    assert!(
        words.contains("red") && words.contains("https://example.org/fusion"),
        "{words}"
    );
    let hash = facts_of(&st, photo_id, "image.phash")?;
    assert_eq!(hash["phash"].as_str().map(str::len), Some(16));
    let found =
        fusion_resources::results::search(&st, "label:red node:image.colors", None, 0.0, 20)?;
    assert!(
        pycompat::to_json(&found)
            .to_string()
            .contains(&format!("\"x{photo_id}\"")),
        "{}",
        pycompat::to_json(&found)
    );

    // the GIF: every frame kept as a viewable picture; its colours read off the first; no GPS, no place
    let frames = derivatives_of(&st, gif_id, "image")?;
    assert_eq!(frames.len(), 3, "{frames:?}");
    let home_files = DerivedStore::for_home(&home, &api.env);
    for (key, file, _) in &frames {
        assert!(key.starts_with("frame="));
        assert!(
            home_files.path_of(file).is_ok_and(|p| p.is_file()),
            "{file}"
        );
    }
    let decoded = facts_of(&st, gif_id, "image.decode")?;
    assert_eq!(
        (decoded["frames"].as_i64(), decoded["format"].as_str()),
        (Some(3), Some("gif"))
    );
    assert!(
        derivatives_of(&st, gif_id, "colors")?[0]
            .2
            .contains("\"label\":\"blue\"")
    );
    assert_eq!(facts_of(&st, gif_id, "meta.place")?, Value::Null);

    // faces (the models stood in for: one face in the first stride-32 cell of whatever size it's given; a face's
    // print is its crop's mean colour)
    super::stand_in_models();
    let faces_flow = serde_json::json!({
        "format": 1, "id": "faces-test", "version": 1, "title": "Faces", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "faces", "step": "image.faces"}, {"id": "who", "step": "faces.match"}],
        "edges": [{"from": "faces.detections", "to": "who.detections"}]
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&faces_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let faces_of = |ids: Vec<i64>| -> Result<Vec<ItemInfo>> {
        let run = runner
            .start_run("faces-test", Scope::Ids { ids }, RunOptions::default())
            .map_err(|p| fail(format!("{p:?}")))?;
        let items = wait_done(&runner, &run)?;
        assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
        Ok(items)
    };
    // recognition off (the default): faces are found, nobody is printed
    faces_of(vec![photo_id])?;
    let found = derivatives_of(&st, photo_id, "faces")?;
    assert!(
        found[0].2.contains("\"label\":\"face\"") && found[0].2.contains("\"frontal\":true"),
        "{found:?}"
    );
    let crops = derivatives_of(&st, photo_id, "face")?;
    assert_eq!(crops.len(), 1, "{crops:?}");
    assert!(home_files.path_of(&crops[0].1).is_ok_and(|p| p.is_file()));
    assert_eq!(facts_of(&st, photo_id, "image.faces")?["faces"], 1);
    let none = crate::faces::overview(&st, &crate::faces::load(&home))?;
    assert_eq!(none["faces"], 0, "{none}");
    // on: the face is printed and put in a group of its own; named, a copy of the photo is taken for that person
    crate::faces::save(&home, &serde_json::json!({"recognize": true})).map_err(fail)?;
    faces_of(vec![photo_id])?;
    let seen = crate::faces::overview(&st, &crate::faces::load(&home))?;
    assert_eq!(
        (
            seen["faces"].as_i64(),
            seen["groups"].as_array().map(Vec::len)
        ),
        (Some(1), Some(1)),
        "{seen}"
    );
    let group = seen["groups"][0]["group"].as_i64().unwrap_or(0);
    let named = crate::faces::name(
        &st,
        &[seen["groups"][0]["cover"]["id"].as_i64().unwrap_or(0)],
        "Ali Khan",
    )?;
    assert_eq!(named["faces"], 1);
    assert!(group > 0);
    let copy = pics.join("IMG_0002.jpg");
    std::fs::copy(&photo, &copy).map_err(os)?;
    let copy_id = added(&st, &copy)?;
    faces_of(vec![copy_id])?;
    assert_eq!(
        facts_of(&st, copy_id, "faces.match")?["people"],
        serde_json::json!(["Ali Khan"])
    );
    let pictures = crate::faces::search(&st, "ali khan", 10)?;
    assert_eq!(
        pictures["pictures"].as_array().map(Vec::len),
        Some(2),
        "{pictures}"
    );
    // a video (ADR-073): the built-in Faces in videos flow over its keyframes (the photo, a black frame, the photo
    // again, its lower half covered so it isn't a near-repeat): a print on each keyframe, Ali found on both photo
    // frames (one person on frame after frame, which matching a whole file as one picture refused)
    if let Some(ffmpeg) = fusion_reads::tools::find("ffmpeg", "") {
        let video = pics.join("meeting.mp4");
        let made = std::process::Command::new(&ffmpeg)
            .args(["-nostdin", "-hide_banner", "-loglevel", "error", "-y", "-loop", "1", "-t", "2", "-i"])
            .arg(&photo)
            .args(["-f", "lavfi", "-i", "color=black:size=800x600:rate=5:duration=2", "-loop", "1", "-t", "2", "-i"])
            .arg(&photo)
            .args([
                "-filter_complex",
                "[0:v]scale=800:600,fps=5,setsar=1[a];[1:v]setsar=1[b];[2:v]scale=800:600,fps=5,drawbox=x=0:y=300:w=800:h=300:color=white:t=fill,setsar=1[c];\
                 [a][b][c]concat=n=3:v=1:a=0,format=yuv420p[v]",
                "-map", "[v]", "-c:v", "mpeg4", "-q:v", "2",
            ])
            .arg(&video)
            .status()
            .map_err(os)?;
        assert!(made.success(), "ffmpeg couldn't make the video");
        let video_id = added(&st, &video)?;
        let run = runner
            .start_run(
                builtin::VIDEO_FACES,
                Scope::Ids {
                    ids: vec![video_id],
                },
                RunOptions::default(),
            )
            .map_err(|p| fail(format!("{p:?}")))?;
        let items = wait_done(&runner, &run)?;
        assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
        let crops = derivatives_of(&st, video_id, "face")?;
        assert_eq!(crops.len(), 3, "{crops:?}");
        assert!(
            crops
                .iter()
                .all(|c| c.0.starts_with("t=") && c.0.contains("/face=000")),
            "{crops:?}"
        );
        assert_eq!(facts_of(&st, video_id, "image.faces")?["faces"], 3);
        assert_eq!(
            facts_of(&st, video_id, "faces.match")?["people"],
            serde_json::json!(["Ali Khan"])
        );
        let theirs = crate::faces::prints(&st, None, None, Some(video_id), 10)?;
        // one print a keyframe; both photo frames are Ali (the stand-in print can't tell the black frame apart well)
        let who = |t: &str| {
            theirs["prints"].as_array().and_then(|a| {
                a.iter()
                    .find(|p| p["face"] == format!("{t}/face=000"))
                    .map(|p| p["person"].clone())
            })
        };
        assert_eq!(
            theirs["prints"].as_array().map(Vec::len),
            Some(3),
            "{theirs}"
        );
        assert_eq!(
            who("t=000000.000"),
            Some(serde_json::json!("Ali Khan")),
            "{theirs}"
        );
        assert_eq!(
            who("t=000004.000"),
            Some(serde_json::json!("Ali Khan")),
            "{theirs}"
        );
        let found = crate::faces::search(&st, "ali khan", 10)?;
        assert!(
            found["pictures"]
                .as_array()
                .is_some_and(|a| a.iter().any(|p| p["resource"] == format!("x{video_id}"))),
            "{found}"
        );
        // the player's timeline: the video as a recording, its faces at their keyframes' times, and the face of
        // the person whose voice speaks in it (Ali Khan, named as a voice too)
        let x = |sql: &str| fusion_reads::db::exec(&st, sql, &[]);
        fusion_reads::db::exec(
            &st,
            "INSERT INTO media(id, path, name, has_video, first_seen, updated) VALUES (9001, ?, 'faces.mp4', 1, 1, 1)",
            &[fusion_reads::py::s(video.to_string_lossy().into_owned())],
        )?;
        fusion_reads::db::exec(
            &st,
            "UPDATE resources SET media_id = 9001 WHERE id = ?",
            &[fusion_reads::py::int(video_id)],
        )?;
        x(
            "INSERT INTO speakers(media_id, label, voice_id) SELECT 9001, 'SPEAKER_00', id FROM voices WHERE name = 'Ali Khan'",
        )?;
        x("INSERT INTO voices(name) VALUES ('Nobody Seen')")?;
        x(
            "INSERT INTO speakers(media_id, label, voice_id) SELECT 9001, 'SPEAKER_01', id FROM voices WHERE name = 'Nobody Seen'",
        )?;
        fusion_reads::db::commit(&st)?;
        let on = crate::faces::on_timeline(&st, 9001)?;
        let times: Vec<f64> = on["faces"]
            .as_array()
            .map(|a| a.iter().filter_map(|f| f["t"].as_f64()).collect())
            .unwrap_or_default();
        assert_eq!(times.len(), 3, "{on}");
        assert!(
            times.windows(2).all(|w| w[0] <= w[1]) && times[0] == 0.0,
            "{on}"
        );
        assert_eq!(on["faces"][0]["person"], "Ali Khan", "{on}");
        assert!(
            on["faces"][0]["image"]
                .as_str()
                .is_some_and(|i| i.contains("/derivatives/")),
            "{on}"
        );
        assert!(
            on["voices"]["Ali Khan"]
                .as_str()
                .is_some_and(|i| i.contains("/derivatives/")),
            "{on}"
        );
        assert_eq!(on["voices"]["Nobody Seen"], serde_json::Value::Null, "{on}");
        // (and back to a video of its own: the flows after this find it by its path)
        x("UPDATE resources SET media_id = NULL WHERE media_id = 9001")?;
        x("DELETE FROM media WHERE id = 9001")?;
        fusion_reads::db::commit(&st)?;
        let ids: Vec<i64> = theirs["prints"]
            .as_array()
            .map(|a| a.iter().filter_map(|p| p["id"].as_i64()).collect())
            .unwrap_or_default();
        crate::faces::forget(&st, &serde_json::json!({"prints": ids}))?;
    } else {
        eprintln!("no ffmpeg here: the video part of the faces test is skipped");
    }
    // the same person as the voice side's: one voices row
    let people = fusion_reads::db::scalar(
        &st,
        "SELECT COUNT(*) FROM voices WHERE name = 'Ali Khan'",
        &[],
    )?;
    assert_eq!(people, Py::Int(1.into()));
    // the face index as nodes (ADR-066): another copy indexed (grouped, nobody named, though it looks like Ali),
    // found by Face search for Ali, then tagged as Sara by Tag a person's face
    let tools_flow = serde_json::json!({
        "format": 1, "id": "face-tools", "version": 1, "title": "Face tools", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "faces", "step": "image.faces"}, {"id": "idx", "step": "face.index"},
                  {"id": "find", "step": "face.search", "params": {"name": "Ali Khan", "min_similarity": 0.0}},
                  {"id": "tag", "step": "face.tag", "params": {"name": "Sara", "which": "all"}}],
        "edges": [{"from": "faces.detections", "to": "idx.detections"}, {"from": "idx.count", "to": "find.go"},
                  {"from": "find.faces", "to": "tag.go"}]
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&tools_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let third = pics.join("IMG_0003.jpg");
    std::fs::copy(&photo, &third).map_err(os)?;
    let third_id = added(&st, &third)?;
    let run = runner
        .start_run(
            "face-tools",
            Scope::Ids {
                ids: vec![third_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    let tagged = crate::faces::prints(&st, None, None, Some(third_id), 10)?;
    assert_eq!(
        (
            tagged["prints"][0]["person"].as_str(),
            tagged["prints"][0]["how"].as_str()
        ),
        (Some("Sara"), Some("named")),
        "{tagged}"
    );
    let like_ali =
        crate::faces::person_print(&st, "ali khan")?.ok_or_else(|| fail("Ali has no print"))?;
    let near = crate::faces::similar_vec(
        &st,
        &like_ali,
        fusion_images::faces::EMBED_MODEL_NAME,
        &[],
        None,
        10,
        0.0,
    )?;
    assert!(
        near.iter().any(|f| f["resource"] == format!("x{third_id}")),
        "{near:?}"
    );
    crate::faces::forget(&st, &serde_json::json!({"person": "Sara"}))?;

    // "not Ali": unnamed and never matched to Ali again; forgotten, nothing is left
    let theirs = crate::faces::prints(&st, None, None, Some(copy_id), 10)?;
    let copy_print = theirs["prints"][0]["id"].as_i64().unwrap_or(0);
    assert_eq!(theirs["prints"][0]["how"], "matched");
    crate::faces::unname(&st, &[copy_print])?;
    faces_of(vec![copy_id])?;
    let again = crate::faces::prints(&st, None, None, Some(copy_id), 10)?;
    assert_eq!(again["prints"][0]["person"], Value::Null, "{again}");
    let gone = crate::faces::forget(&st, &serde_json::json!({"all": true}))?;
    assert_eq!(gone["forgotten"], 2);

    // what it shows (CLIP stood in for: words with "dog" or "red" read as red, "cat" or "blue" as blue, the rest green)
    super::stand_in_words();
    let embed_flow = serde_json::json!({
        "format": 1, "id": "embed-test", "version": 1, "title": "What it shows", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "embed", "step": "image.embed"}], "edges": []
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&embed_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "embed-test",
            Scope::Ids {
                ids: vec![photo_id, gif_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    let kept = fusion_reads::db::scalar(&st, "SELECT COUNT(*) FROM picture_vectors", &[])?;
    assert_eq!(kept, Py::Int(2.into()));
    let tags = derivatives_of(&st, photo_id, "tags")?;
    assert!(tags[0].2.contains("\"label\":\"dog\""), "{tags:?}");
    assert!(texts_of(&st, gif_id)?.contains("cat"));
    let red = crate::pictures::search(&st, "something red", 10).map_err(|e| fail(e.message))?;
    assert_eq!(
        red["pictures"][0]["resource"],
        format!("x{photo_id}"),
        "{red}"
    );
    let blue = crate::pictures::search(&st, "a blue sky", 10).map_err(|e| fail(e.message))?;
    assert_eq!(
        blue["pictures"][0]["resource"],
        format!("x{gif_id}"),
        "{blue}"
    );

    // objects and finds (OWLv2 stood in for: the first thing named, in the top left quarter of the square)
    fusion_images::infer::set_prompted_runner(Box::new(|id, texts, inputs| {
        assert_eq!((id, inputs[0].name.as_str()), ("owlv2", "pixel_values"));
        let q = texts.len();
        let mut logits = vec![-10.0f32; 3600 * q];
        logits[0] = 5.0;
        let mut boxes = vec![0.0f32; 3600 * 4];
        boxes[..4].copy_from_slice(&[0.25, 0.25, 0.5, 0.5]);
        let mut l = fusion_images::infer::Tensor::new(vec![1, 3600, q], logits);
        l.name = "logits".into();
        let mut b = fusion_images::infer::Tensor::new(vec![1, 3600, 4], boxes);
        b.name = "pred_boxes".into();
        Ok(vec![l, b])
    }));
    let things_flow = serde_json::json!({
        "format": 1, "id": "things-test", "version": 1, "title": "Things", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "objects", "step": "image.detect"},
                  {"id": "find", "step": "image.find", "params": {"find": "a red umbrella, a whiteboard"}}],
        "edges": []
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&things_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "things-test",
            Scope::Ids {
                ids: vec![photo_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    assert_eq!(
        facts_of(&st, photo_id, "image.detect")?["objects"],
        serde_json::json!({"dog": 1})
    );
    let objects = derivatives_of(&st, photo_id, "objects")?;
    assert!(
        objects[0].2.contains("\"label\":\"dog\"") && objects[0].2.contains("\"box\""),
        "{objects:?}"
    );
    let found = derivatives_of(&st, photo_id, "found")?;
    assert!(
        found[0].2.contains("\"label\":\"a red umbrella\""),
        "{found:?}"
    );
    let words = texts_of(&st, photo_id)?;
    assert!(
        words.contains("dog") && words.contains("a red umbrella"),
        "{words}"
    );

    // the built-in captioner (BLIP stood in for): its made-up opening word dropped, kept as a caption and as words
    fusion_images::infer::set_caption_runner(Box::new(|id, prompt, pixels| match id {
        "blip" => {
            assert_eq!(
                (prompt, pixels.shape.as_slice()),
                ("", &[1usize, 3, 384, 384][..])
            );
            Ok("arafed dog sitting on a red blanket".into())
        }
        // Florence-2 (ADR-071) answers as its task prompt asks
        _ if prompt.starts_with("Describe with a paragraph") => {
            Ok("A brown dog sits on a red blanket. The blanket is on a wooden floor.".into())
        }
        _ if prompt.starts_with("Locate the phrases") => {
            Ok("a red blanket<loc_100><loc_200><loc_600><loc_900>".into())
        }
        _ if prompt.starts_with("What is the text") => Ok(
            "</s>HAPPY EID<loc_100><loc_100><loc_500><loc_100><loc_500><loc_200><loc_100><loc_200>"
                .into(),
        ),
        _ => Err(format!("unexpected prompt {prompt}")),
    }));
    let describe_flow = serde_json::json!({
        "format": 1, "id": "describe-test", "version": 1, "title": "Describe", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "d", "step": "image.describe"}], "edges": []
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&describe_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "describe-test",
            Scope::Ids {
                ids: vec![photo_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    let captions = derivatives_of(&st, photo_id, "caption")?;
    assert!(
        captions.iter().any(
            |c| c.2.contains("\"caption\":\"Dog sitting on a red blanket\"")
                && c.2.contains("blip-large-q4k")
        ),
        "{captions:?}"
    );
    let words = texts_of(&st, photo_id)?;
    assert!(words.contains("Dog sitting on a red blanket"), "{words}");

    // Florence-2 for the same three jobs: a paragraph, a phrase found, the text read with its place
    let florence_flow = serde_json::json!({
        "format": 1, "id": "florence-test", "version": 1, "title": "Florence", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "d", "step": "image.describe", "params": {"model": "florence-2", "detail": "paragraph"}},
                  {"id": "f", "step": "image.find", "params": {"model": "florence-2", "find": "a red blanket"}},
                  {"id": "o", "step": "image.ocr", "params": {"engine": "florence-2"}}],
        "edges": []
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&florence_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "florence-test",
            Scope::Ids {
                ids: vec![photo_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    let captions = derivatives_of(&st, photo_id, "caption")?;
    assert!(
        captions
            .iter()
            .any(|c| c.2.contains("The blanket is on a wooden floor.")
                && c.2.contains("florence-2-base-ft-q8")),
        "{captions:?}"
    );
    let found = derivatives_of(&st, photo_id, "found")?;
    assert!(
        found
            .iter()
            .any(|f| f.2.contains("\"label\":\"a red blanket\"") && f.2.contains("florence-2")),
        "{found:?}"
    );
    let read = derivatives_of(&st, photo_id, "ocr")?;
    assert!(
        read.iter()
            .any(|r| r.2.contains("\"text\":\"HAPPY EID\"")
                && r.2.contains("[0.1005,0.1005,0.4,0.1]")),
        "{read:?}"
    );
    let words = texts_of(&st, photo_id)?;
    assert!(words.contains("HAPPY EID"), "{words}");

    // sensitive content: the red photo reads as "a photo of a gun" to the stand-in CLIP (red), so weapons is flagged
    let moderate_flow = serde_json::json!({
        "format": 1, "id": "moderate-test", "version": 1, "title": "Sensitive", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "m", "step": "image.moderate"}], "edges": []
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&moderate_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "moderate-test",
            Scope::Ids {
                ids: vec![photo_id, gif_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    let red = facts_of(&st, photo_id, "image.moderate")?;
    assert_eq!(
        red["moderation"]["flagged"],
        serde_json::json!(["weapons"]),
        "{red}"
    );
    assert!(
        red["moderation"]["nudity"]
            .as_f64()
            .is_some_and(|n| n < 0.01)
    );
    let blue = facts_of(&st, gif_id, "image.moderate")?;
    assert_eq!(
        blue["moderation"]["flagged"],
        serde_json::json!([]),
        "{blue}"
    );

    // written metadata: a Lightroom sidecar and Takeout's JSON beside the photo; Takeout's fix (Lahore) named offline
    std::fs::write(
        pics.join("IMG_0001.xmp"),
        r#"<x:xmpmeta xmlns:x="adobe:ns:meta/"><rdf:RDF><rdf:Description xmp:Rating="4">
           <dc:title><rdf:Alt><rdf:li>Launch day at the office</rdf:li></rdf:Alt></dc:title>
           <dc:subject><rdf:Bag><rdf:li>family</rdf:li><rdf:li>eid</rdf:li></rdf:Bag></dc:subject>
           </rdf:Description></rdf:RDF></x:xmpmeta>"#,
    )
    .map_err(os)?;
    std::fs::write(
        pics.join("IMG_0001.jpg.supplemental-metadata.json"),
        r#"{"title": "IMG_0001.jpg", "geoData": {"latitude": 31.5204, "longitude": 74.3587},
            "people": [{"name": "Ali Khan"}]}"#,
    )
    .map_err(os)?;
    let written_flow = serde_json::json!({
        "format": 1, "id": "written-test", "version": 1, "title": "Written", "enabled": true,
        "triggers": ["manual"], "takes": {"op": "kind", "any": ["image"]},
        "nodes": [{"id": "side", "step": "meta.sidecar"}, {"id": "where", "step": "meta.place"}],
        "edges": [{"from": "side.facts", "to": "where.facts"}]
    });
    runner
        .put_flow(
            fusion_flow::Flow::from_json(&written_flow.to_string())
                .map_err(|p| fail(format!("{p:?}")))?,
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let run = runner
        .start_run(
            "written-test",
            Scope::Ids {
                ids: vec![photo_id],
            },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    assert!(items.iter().all(|i| i.state == "done"), "{items:?}");
    let written = facts_of(&st, photo_id, "meta.sidecar")?;
    assert_eq!(
        (
            written["title"].as_str(),
            written["rating"].as_i64(),
            written["people"].clone(),
            written["from"].clone()
        ),
        (
            Some("Launch day at the office"),
            Some(4),
            serde_json::json!(["Ali Khan"]),
            serde_json::json!(["xmp-sidecar", "takeout"])
        ),
        "{written}"
    );
    let words = texts_of(&st, photo_id)?;
    assert!(
        words.contains("family, eid") && words.contains("Ali Khan"),
        "{words}"
    );
    let place = facts_of(&st, photo_id, "meta.place")?.to_string();
    assert!(place.contains("Pakistan"), "{place}");
    // the tagged name points at the one person record the faces above made, and finds the photo
    let people = fusion_reads::db::scalar(
        &st,
        "SELECT COUNT(*) FROM voices WHERE name = 'Ali Khan' COLLATE NOCASE",
        &[],
    )?;
    assert_eq!(people, Py::Int(1.into()));
    let photo = format!("x{photo_id}");
    let is_tagged = |found: &Value| {
        found["pictures"]
            .as_array()
            .into_iter()
            .flatten()
            .any(|p| p["resource"] == photo.as_str() && p["how"] == "tagged")
    };
    let found = crate::faces::search(&st, "ali khan", 50)?;
    assert!(is_tagged(&found), "{found}");
    crate::faces::tag_people(&st, photo_id, &[], "sidecar")?;
    let found = crate::faces::search(&st, "ali khan", 50)?;
    assert!(!is_tagged(&found), "{found}");

    // the built-in `pictures` flow (every new picture by itself): by hand over the pictures already here (the
    // "Look at my pictures" button: scope all, in the background), each step done with the models stood in for (OCR
    // off: its own test reads with real models); then a picture catalogued now runs through it with nobody asking
    let run = runner
        .start_run(
            builtin::PICTURES,
            Scope::All,
            RunOptions {
                backfill: true,
                off: vec!["ocr".into()],
                ..RunOptions::default()
            },
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_done(&runner, &run)?;
    let state = |items: &[ItemInfo], rid: i64, node: &str| {
        items
            .iter()
            .find(|i| i.resource == rid && i.node == node)
            .map(|i| i.state.clone())
            .unwrap_or_default()
    };
    for node in [
        "meta", "place", "sidecar", "decode", "colors", "codes", "phash", "embed", "objects",
        "caption", "moderate",
    ] {
        assert_eq!(state(&items, photo_id, node), "done", "{node}: {items:?}");
        assert_eq!(state(&items, gif_id, node), "done", "{node}: {items:?}");
    }
    assert_eq!(state(&items, broken_id, "decode"), "failed", "{items:?}");
    assert!(
        items
            .iter()
            .all(|i| i.resource == broken_id || i.node != "ocr"),
        "OCR was off: {items:?}"
    );
    let beach = pics.join("beach.png");
    RgbaImage::from_pixel(64, 48, Rgba([20, 60, 230, 255]))
        .save(&beach)
        .map_err(|e| fail(e.to_string()))?;
    let beach_id = added(&st, &beach)?;
    let end = Instant::now() + Duration::from_secs(60);
    let live = loop {
        let runs = runner.runs(50).map_err(|e| fail(e.to_string()))?;
        let mut got = Vec::new();
        for r in runs
            .iter()
            .filter(|r| r.flow == builtin::PICTURES && r.trigger == "resource.added")
        {
            got.extend(
                runner
                    .items(&RunId(r.id.clone()), &ItemFilter::default(), None, 200)
                    .map_err(|e| fail(e.to_string()))?,
            );
        }
        if [
            "decode", "embed", "objects", "caption", "moderate", "colors",
        ]
        .iter()
        .all(|n| state(&got, beach_id, n) == "done")
        {
            break got;
        }
        if Instant::now() > end {
            return Err(fail(format!("the new picture wasn't looked at: {got:?}")));
        }
        std::thread::sleep(Duration::from_millis(100));
    };
    assert!(
        !live
            .iter()
            .any(|i| i.resource == photo_id || i.resource == gif_id),
        "only what came in after the flow was taken: {live:?}"
    );
    let vectors = fusion_reads::db::scalar(
        &st,
        "SELECT COUNT(*) FROM picture_vectors WHERE resource_id = ?",
        &[Py::Int(beach_id.into())],
    )?;
    assert_eq!(vectors, Py::Int(1.into()));
    let blue = crate::pictures::search(&st, "a blue sky", 10).map_err(|e| fail(e.message))?;
    assert!(
        blue["pictures"]
            .as_array()
            .into_iter()
            .flatten()
            .take(2)
            .any(|p| p["resource"] == format!("x{beach_id}")),
        "{blue}"
    );
    // a video's keyframes read by CLIP too (video-frames v3, OCR off here): a vector per keyframe, and words find the
    // video at its best keyframe, with its time and the keyframe's picture
    let video = pics.join("meeting.mp4");
    if video.is_file() {
        let video_id = added(&st, &video)?;
        let run = runner
            .start_run(
                builtin::VIDEO_FRAMES,
                Scope::Ids {
                    ids: vec![video_id],
                },
                RunOptions {
                    // (v5's other model nodes have their own tests)
                    off: ["ocr", "caption", "objects", "faces", "restore", "upscale"]
                        .map(String::from)
                        .to_vec(),
                    ..RunOptions::default()
                },
            )
            .map_err(|p| fail(format!("{p:?}")))?;
        let items = wait_done(&runner, &run)?;
        assert_eq!(state(&items, video_id, "embed"), "done", "{items:?}");
        // v5: a lookalike hash per keyframe, and the scenes
        assert_eq!(state(&items, video_id, "phash"), "done", "{items:?}");
        assert_eq!(state(&items, video_id, "scenes"), "done", "{items:?}");
        let hashes = fusion_reads::db::scalar(
            &st,
            "SELECT COUNT(*) FROM picture_hashes WHERE resource_id = ? AND key LIKE 't=%'",
            &[Py::Int(video_id.into())],
        )?;
        assert!(
            fusion_reads::db::i(&hashes).is_some_and(|n| n >= 2),
            "a hash per keyframe: {hashes:?}"
        );
        assert!(!derivatives_of(&st, video_id, "scene")?.is_empty());
        let frames = fusion_reads::db::scalar(
            &st,
            "SELECT COUNT(*) FROM picture_vectors WHERE resource_id = ? AND key LIKE 't=%'",
            &[Py::Int(video_id.into())],
        )?;
        assert!(
            fusion_reads::db::i(&frames).is_some_and(|n| n >= 2),
            "a vector per keyframe: {frames:?}"
        );
        let tags = derivatives_of(&st, video_id, "tags")?;
        assert!(
            tags.iter().all(|t| t.0.starts_with("t=")),
            "tags per keyframe: {tags:?}"
        );
        let red = crate::pictures::search(&st, "something red", 50).map_err(|e| fail(e.message))?;
        let hit = red["pictures"]
            .as_array()
            .and_then(|a| a.iter().find(|p| p["resource"] == format!("x{video_id}")))
            .cloned()
            .unwrap_or_default();
        assert_eq!(hit["kind"], "video", "{red}");
        assert!(
            hit["t"].as_f64().is_some()
                && hit["image"]
                    .as_str()
                    .is_some_and(|i| i.contains("/derivatives/")),
            "found at a keyframe: {hit}"
        );
    }
    rt.block_on(runner.stop(Duration::from_secs(5)));
    Ok(())
}
