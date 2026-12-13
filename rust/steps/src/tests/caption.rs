//! `image.caption` (P10, ADR-057): a picture sent to a stand-in vision model as a JPEG data URL, and its answer kept
//! as a caption with activities, as results and words; the answer's shape tidied.

use fusion_config::Result;
use fusion_flow::Resources as _;
use fusion_flow::step::Values;
use fusion_resources::engine::{self, CatalogueResources};
use serde_json::json;

use super::fake::{Fake, Got};
use super::llm::{home_with_model, sse};
use super::{Kept, dir, env_for, fail, model_turn, os, run_step};
use crate::objects::{Caption, parse_caption, queries};

#[test]
fn an_answer_and_the_things_to_find_are_tidied() {
    let (caption, acts) = parse_caption(&json!({
        "caption": "  A kitchen with a cake on the table. ",
        "activities": ["cooking", "", "Cooking", " baking "]
    }));
    assert_eq!(caption, "A kitchen with a cake on the table.");
    assert_eq!(acts, ["cooking", "baking"]);
    let inputs = Values::new();
    let qs = queries(
        &inputs,
        &json!({"find": "a red umbrella, the whiteboard\nthe whiteboard\n\n"}),
    );
    assert_eq!(qs, ["a red umbrella", "the whiteboard"]);
    let given = Values::from([("q".to_string(), json!("a receipt"))]);
    assert_eq!(queries(&given, &json!({"find": "x"})), ["a receipt"]);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_gets_a_caption_from_the_vision_model() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(std::sync::Arc::new(|g: &Got| {
        let body = g.json();
        let saw = body.to_string().contains("data:image/jpeg;base64,");
        let answer = if saw {
            json!({"caption": "A red sign with a code on it.", "activities": ["reading"]})
        } else {
            json!({"caption": "no picture"})
        };
        sse(
            &answer.to_string(),
            body["model"].as_str().unwrap_or(""),
            None,
        )
    }));
    let d = dir("caption")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let pics = d.0.join("pictures");
    std::fs::create_dir_all(&pics).map_err(os)?;
    let photo = pics.join("IMG_0001.jpg");
    std::fs::write(&photo, fusion_images::fixtures::photo_jpeg()).map_err(os)?;
    let st = engine::open(&api.db_path())?;
    let got = fusion_resources::model::find_path(&st, &photo.to_string_lossy(), true)?;
    let id: i64 = pycompat::to_json(&got)["ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('x'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail("not added"))?;
    let r = CatalogueResources::new(st)
        .views(&[id])
        .map_err(fail)?
        .into_iter()
        .next()
        .ok_or_else(|| fail("no view"))?;
    let out = run_step(
        &Caption::for_tests(),
        &env,
        &r,
        json!({}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.texts[0].text,
        "A red sign with a code on it.\nActivities: reading"
    );
    assert_eq!(out.derivatives[0].kind, "caption");
    let sent = fake.requests();
    let said = sent
        .last()
        .ok_or_else(|| fail("no request"))?
        .json()
        .to_string();
    assert!(
        said.contains("no age, gender"),
        "the system prompt rules out traits"
    );
    Ok(())
}
