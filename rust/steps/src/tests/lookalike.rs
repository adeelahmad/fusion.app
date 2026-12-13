//! The library's duplicates on a catalogue that has kept no file yet (no resources tables): none, not an error
//! (the System page's Find duplicates on a fresh install answered 500 "no such table: resources").

use fusion_config::Result;
use serde_json::{Value, json};

use super::{dir, fail, fixture};
use crate::lookalike;

#[test]
fn duplicates_before_any_file_is_kept_are_none() -> Result<()> {
    let d = dir("lookalike-fresh")?;
    let (_home, api) = fixture(&d)?;
    let req = fusion_reads::api::Request {
        method: "GET".into(),
        ..fusion_reads::api::Request::default()
    };
    let reply = match lookalike::route(&api, "GET /api/library/duplicates", &req) {
        Some(Ok(r)) => r,
        Some(Err(e)) => fusion_reads::api::failure(&e, ""),
        None => return Err(fail("the route is lookalike's")),
    };
    let body = match &reply {
        fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    assert_eq!(reply.status(), 200, "{body}");
    assert_eq!(body["groups"], json!([]));
    assert_eq!(body["counts"], json!({}));
    Ok(())
}

/// Four invented videos: a re-encode of the first (same frames, order, times, length), a shorter cut of it, and one
/// with its scenes in another order. Only the re-encode is the same video; the other two are similar, with a score
/// and why (the owner's report: a similar video was listed as the same video).
#[test]
fn only_a_true_copy_is_the_same_video_and_the_rest_are_similar() -> Result<()> {
    use pycompat::Py;
    let d = dir("lookalike-videos")?;
    let (_home, api) = fixture(&d)?;
    let st = api.store()?;
    fusion_resources::schema::ensure(&st)?;
    let video = |n: i64, seconds: f64| -> Result<i64> {
        fusion_reads::db::exec(
            &st,
            "INSERT INTO resources(uid, kind, name, size, duration, first_seen, updated) \
             VALUES (?, 'video', ?, ?, ?, 0, 0)",
            &[
                Py::Str(format!("{n:016x}")),
                Py::Str(format!("clip-{n}.mp4")),
                Py::Int((1000 + n).into()),
                Py::Float(seconds),
            ],
        )?;
        fusion_reads::db::commit(&st)?;
        let row = fusion_reads::db::one(&st, "SELECT max(id) AS id FROM resources", &[])?;
        row.and_then(|r| fusion_reads::db::i(fusion_reads::db::at(&r, "id")))
            .ok_or_else(|| fail("no id"))
    };
    let scene = |i: u64| i.wrapping_add(1).wrapping_mul(0x9E37_79B9_7F4A_7C15);
    let keep = |rid: i64, frames: &[(f64, u64)]| -> Result<()> {
        for (t, h) in frames {
            lookalike::keep_hash(&st, rid, &format!("t={t:010.3}"), *h)?;
        }
        Ok(())
    };
    let original: Vec<(f64, u64)> = (0..10u64).map(|i| (i as f64 * 6.0, scene(i))).collect();
    let a = video(1, 60.0)?;
    keep(a, &original)?;
    let copy = video(2, 60.3)?;
    keep(
        copy,
        &original
            .iter()
            .map(|(t, h)| (t + 0.1, h ^ 0b11))
            .collect::<Vec<_>>(),
    )?;
    let cut = video(3, 42.0)?;
    keep(cut, &original[..7])?;
    let reordered = video(4, 60.0)?;
    let moved: Vec<(f64, u64)> = original[5..]
        .iter()
        .chain(&original[..5])
        .enumerate()
        .map(|(i, (_, h))| (i as f64 * 6.0, *h))
        .collect();
    keep(reordered, &moved)?;

    let got = lookalike::duplicates(&st, Some("video"), lookalike::COPY_BITS, 100)?;
    let groups = got["groups"].as_array().cloned().unwrap_or_default();
    let refs = |g: &Value| -> Vec<String> {
        g["items"]
            .as_array()
            .map(|i| {
                i.iter()
                    .filter_map(|x| x["resource"].as_str().map(String::from))
                    .collect()
            })
            .unwrap_or_default()
    };
    let same: Vec<&Value> = groups.iter().filter(|g| g["how"] == "same video").collect();
    assert_eq!(same.len(), 1, "{got}");
    assert_eq!(
        refs(same[0]),
        vec![format!("x{a}"), format!("x{copy}")],
        "{got}"
    );
    let similar: Vec<&Value> = groups
        .iter()
        .filter(|g| g["how"] == "similar video")
        .collect();
    assert!(!similar.is_empty(), "{got}");
    for g in &similar {
        let score = g["detail"]["score"].as_f64().unwrap_or(-1.0);
        assert!((0.0..1.0).contains(&score), "{g}");
        assert!(
            g["detail"]["why"].as_array().is_some_and(|w| !w.is_empty()),
            "{g}"
        );
        // the cut and the reordered video are never in a same-video group
        let r = refs(g);
        assert!(r.len() == 2, "{g}");
    }
    let listed: Vec<String> = similar.iter().flat_map(|g| refs(g)).collect();
    assert!(listed.contains(&format!("x{cut}")), "{got}");
    assert!(listed.contains(&format!("x{reordered}")), "{got}");
    // best first
    let scores: Vec<f64> = similar
        .iter()
        .filter_map(|g| g["detail"]["score"].as_f64())
        .collect();
    assert!(scores.windows(2).all(|w| w[0] >= w[1]), "{scores:?}");
    assert_eq!(got["counts"]["same video"], json!(1), "{got}");
    Ok(())
}

/// The Duplicates page opens with the last look at once: before any look it is `never`; a look is kept (with when and
/// how long), and the cached answer is that look; a file's sha256 is kept by path, size and modified time.
#[test]
fn the_last_look_is_kept_and_answered_at_once() -> Result<()> {
    let d = dir("lookalike-last")?;
    let (_home, api) = fixture(&d)?;
    let st = api.store()?;
    fusion_resources::schema::ensure(&st)?;
    assert!(lookalike::last_look(&st, None)?.is_none());
    let found = lookalike::look(&st, Some("video"), lookalike::COPY_BITS, 50, &|_| {})?;
    assert!(found["at"].as_f64().is_some_and(|a| a > 0.0), "{found}");
    assert!(found["seconds"].as_f64().is_some(), "{found}");
    let last = lookalike::last_look(&st, Some("video"))?.ok_or_else(|| fail("no last look"))?;
    assert_eq!(last["at"], found["at"]);
    assert!(
        lookalike::last_look(&st, None)?.is_none(),
        "kinds are kept apart"
    );
    // the route: cached=1 answers the kept look
    let req = fusion_reads::api::Request {
        method: "GET".into(),
        query: [
            ("kind".to_string(), "video".to_string()),
            ("cached".to_string(), "1".to_string()),
        ]
        .into_iter()
        .collect(),
        ..fusion_reads::api::Request::default()
    };
    let reply = match lookalike::route(&api, "GET /api/library/duplicates", &req) {
        Some(Ok(r)) => r,
        Some(Err(e)) => fusion_reads::api::failure(&e, ""),
        None => return Err(fail("the route is lookalike's")),
    };
    let body = match &reply {
        fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    assert_eq!(reply.status(), 200, "{body}");
    assert_eq!(body["at"], found["at"], "{body}");
    Ok(())
}
