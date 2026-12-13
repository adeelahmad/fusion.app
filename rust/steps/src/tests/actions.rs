//! `video.actions` (SC.5, ADR-054): a model's answer tidied, a pair's results and searchable text, the messages a pair
//! makes (both pictures as data URLs, the text read on each, the task); then the step over two keyframes against a
//! stand-in vision model.

use std::collections::BTreeMap;
use std::path::PathBuf;

use fusion_config::Result;
use fusion_flow::Step as _;
use fusion_flow::step::Values;
use fusion_resources::DerivedStore;
use fusion_resources::model::{self, NewDerivative, NewText};
use serde_json::{Value, json};

use super::fake::{Fake, Got};
use super::llm::{home_with_model, recording, sse};
use super::{Kept, dir, env_for, fail, model_turn, os, run_step};
use crate::actions::{
    InferActions, Inferred, Shot, describe, items, messages, outputs, pairs, parse, summary,
};

fn shot(key: &str, t: f64, file: PathBuf, text: &str) -> Shot {
    Shot {
        key: key.into(),
        t: Some(t),
        file,
        text: text.into(),
    }
}

#[test]
fn a_models_answer_is_tidied() {
    let got = parse(&json!({
        "changed": "The invoice was saved",
        "app": "Numbers",
        "confidence": 1.7,
        "actions": [
            {"type": "Left Click", "target": "Save", "box": [0.8, 0.05, 0.05, 0.03]},
            {"type": "typing", "text": "4721", "target": "Invoice number"},
            {"type": "hotkey", "keys": "cmd+s"},
            {"type": "scroll_down"},
            {"type": "teleport", "target": "somewhere", "box": [2, 0, 1]},
            {"type": ""}
        ]
    }));
    assert_eq!(
        (got.changed.as_str(), got.app.as_str(), got.confidence),
        ("The invoice was saved", "Numbers", Some(1.0))
    );
    let kinds: Vec<&str> = got.actions.iter().map(|a| a.kind.as_str()).collect();
    assert_eq!(
        kinds,
        ["click", "type", "key", "scroll", "other"],
        "an empty one is dropped"
    );
    assert_eq!(got.actions[0].r#box, Some([0.8, 0.05, 0.05, 0.03]));
    assert_eq!(
        got.actions[4].r#box, None,
        "a box that isn't four fractions is left out"
    );
    assert_eq!(got.actions[3].direction, "down");
    let words: Vec<String> = got.actions.iter().map(describe).collect();
    assert_eq!(
        words,
        [
            "click \"Save\"",
            "type \"4721\" in \"Invoice number\"",
            "key cmd+s",
            "scroll down",
            "other \"somewhere\""
        ]
    );
    assert_eq!(
        summary(&got).lines().next(),
        Some("The invoice was saved"),
        "what changed comes first"
    );
    assert_eq!(
        items(&got)[0],
        json!({"text": "click \"Save\"", "label": "click", "box": [0.8, 0.05, 0.05, 0.03],
                                       "target": "Save", "typed": "", "keys": "", "direction": ""})
    );
}

#[test]
fn each_pair_is_one_result_under_its_later_keyframe() {
    let a = shot("t=000001.000", 1.0, PathBuf::from("a.jpg"), "");
    let b = shot("t=000004.000", 4.0, PathBuf::from("b.jpg"), "");
    let c = shot("t=000009.000", 9.0, PathBuf::from("c.jpg"), "");
    let ps = pairs(vec![c.clone(), a.clone(), b.clone()], 10);
    assert_eq!(
        ps.iter()
            .map(|(x, y)| (x.key.as_str(), y.key.as_str()))
            .collect::<Vec<_>>(),
        [
            ("t=000001.000", "t=000004.000"),
            ("t=000004.000", "t=000009.000")
        ],
        "in time order"
    );
    assert_eq!(pairs(vec![a.clone(), b.clone(), c.clone()], 1).len(), 1);
    let saved = parse(&json!({"changed": "Saved", "actions": [{"type": "key", "keys": "cmd+s"}]}));
    let out = outputs(
        &[
            (a.clone(), b.clone(), saved),
            (b.clone(), c.clone(), Inferred::default()),
        ],
        &json!({"executor": "llm:main/vl-1"}),
    );
    assert_eq!(
        out.derivatives.len(),
        1,
        "a pair where nothing changed leaves nothing"
    );
    let d = &out.derivatives[0];
    assert_eq!(
        (d.kind.as_str(), d.key.as_str(), d.t0, d.t1),
        ("actions", "t=000004.000", Some(1.0), Some(4.0))
    );
    assert_eq!(d.parent.as_deref(), Some("keyframe:t=000004.000"));
    let data = d.data.clone().unwrap_or(Value::Null);
    assert_eq!(
        (
            data["items"][0]["label"].clone(),
            data["from"].clone(),
            data["model"].clone()
        ),
        (json!("key"), json!("t=000001.000"), json!("llm:main/vl-1"))
    );
    assert_eq!(out.texts.len(), 1);
    assert_eq!(out.texts[0].text, "Saved\nkey cmd+s");
    assert_eq!(
        (out.texts[0].t0, out.texts[0].derivative.as_deref()),
        (Some(4.0), Some("actions:t=000004.000"))
    );
    assert_eq!(
        out.values["actions"].as_array().map(Vec::len),
        Some(2),
        "every pair is in the value"
    );
    assert!(
        InferActions::for_tests().spec().role.allows(&out).is_ok(),
        "an extract node may write these"
    );
}

#[test]
fn a_pair_is_asked_with_both_pictures_and_their_text() -> Result<()> {
    let d = dir("actions-msg")?;
    let (pa, pb) = (d.0.join("a.jpg"), d.0.join("b.png"));
    std::fs::write(&pa, b"\xff\xd8 before").map_err(os)?;
    std::fs::write(&pb, b"\x89PNG after").map_err(os)?;
    let m = messages(
        &shot("a", 1.0, pa, "Invoice draft"),
        &shot("b", 4.0, pb, ""),
        "file this month's invoices",
    )
    .map_err(|e| fail(e.to_string()))?;
    let v = pycompat::to_json(&pycompat::Py::List(m));
    assert_eq!(v[0]["role"], json!("system"));
    let parts = v[1]["content"].as_array().cloned().unwrap_or_default();
    let images: Vec<&str> = parts
        .iter()
        .filter_map(|p| p["image_url"]["url"].as_str())
        .collect();
    assert_eq!(images.len(), 2);
    assert!(
        images[0].starts_with("data:image/jpeg;base64,")
            && images[1].starts_with("data:image/png;base64,")
    );
    let text: String = parts.iter().filter_map(|p| p["text"].as_str()).collect();
    for want in [
        "file this month's invoices",
        "BEFORE at 1.0 s",
        "Invoice draft",
        "AFTER at 4.0 s",
        "(no text read)",
        "JSON Schema",
    ] {
        assert!(text.contains(want), "{want}: {text}");
    }
    Ok(())
}

/// A vision model stand-in: it says what changed when it got two pictures, else that it saw none.
fn vision_server() -> super::fake::Script {
    std::sync::Arc::new(|g: &Got| {
        let body = g.json();
        let pictures = body["messages"]
            .as_array()
            .map(|ms| {
                ms.iter()
                    .filter_map(|m| m["content"].as_array())
                    .flatten()
                    .filter(|p| p["type"] == "image_url")
                    .count()
            })
            .unwrap_or(0);
        let answer = if pictures == 2 {
            json!({"changed": "The invoice number was typed and the file saved", "app": "Numbers",
                   "actions": [{"type": "type", "text": "4721", "target": "Invoice"}, {"type": "key", "keys": "cmd+s"}]})
        } else {
            json!({"changed": format!("saw {pictures} pictures"), "actions": []})
        };
        sse(
            &answer.to_string(),
            body["model"].as_str().unwrap_or(""),
            None,
        )
    })
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn two_keyframes_give_the_actions_between_them() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(vision_server());
    let d = dir("actions-run")?;
    let (home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let r = recording(&api, 2)?;
    let st = api.store()?;
    let derived = DerivedStore::for_home(&home, &api.env);
    let memo = fusion_flow::memo::key("video.keyframes", 1, &json!({}), &BTreeMap::new(), "");
    let mut frames = Vec::new();
    for (t, text) in [(1.0, "Invoice draft"), (4.0, "Invoice 4721 saved")] {
        let stored = derived.put(
            &memo,
            &format!("t{t}.jpg"),
            format!("\u{ff}\u{d8} at {t}").as_bytes(),
        )?;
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
        frames.push(json!({"t": t, "key": key}));
    }
    let out = run_step(
        &InferActions::for_tests(),
        &env,
        &r,
        json!({"task": "file the invoice"}),
        Values::from([("frames".to_string(), Value::Array(frames))]),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.derivatives.len(), 1);
    assert_eq!(
        out.texts[0].text,
        "The invoice number was typed and the file saved\ntype \"4721\" in \"Invoice\"\nkey cmd+s"
    );
    assert_eq!(out.texts[0].t0, Some(4.0));
    let sent = fake.requests();
    let chat = sent.last().ok_or_else(|| fail("no request"))?;
    assert_eq!(chat.path, "/v1/chat/completions");
    let said = chat.json().to_string();
    for want in [
        "file the invoice",
        "Invoice draft",
        "Invoice 4721 saved",
        "data:image/jpeg;base64,",
    ] {
        assert!(said.contains(want), "{want}");
    }
    Ok(())
}

// ------------------------------------------------------------------------------------------------ review (SC.6)

fn call(
    api: &std::sync::Arc<fusion_reads::api::Api>,
    route: &str,
    params: &[(&str, &str)],
    body: Value,
) -> (u16, Value) {
    let req = fusion_reads::api::Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
        ..fusion_reads::api::Request::default()
    };
    let reply = match crate::actions::route(api, route, &req) {
        Some(Ok(r)) => r,
        Some(Err(e)) => fusion_reads::api::failure(&e, ""),
        None => return (404, Value::Null),
    };
    let json = match &reply {
        fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn step1(t: f64, reviewed: bool, actions: Value) -> crate::actions::Step1 {
    crate::actions::Step1 {
        t: Some(t),
        digest: "ab".repeat(32),
        mime: "image/jpeg".into(),
        changed: "Saved".into(),
        actions,
        reviewed,
    }
}

#[test]
fn which_steps_become_rows() {
    use crate::actions::{ACTION_PROMPT, action_examples};
    let steps = [
        step1(1.0, true, json!([{"type": "key", "keys": "cmd+s"}])),
        step1(2.0, false, json!([{"type": "click", "target": "Send"}])),
        step1(3.0, true, json!([])),
        step1(
            4.0,
            true,
            json!([{"type": "type", "text": "ali@example.com"}]),
        ),
    ];
    let mask = |t: &str| -> (String, Vec<fusion_datasets::mask::MaskSpan>) {
        match t.find("ali@example.com") {
            Some(at) => (
                t.replace("ali@example.com", "[EMAIL]"),
                vec![fusion_datasets::mask::MaskSpan {
                    field: "output".into(),
                    start: at,
                    end: at + 7,
                    kind: "email".into(),
                    rule: "email".into(),
                    how: "pseudonym".into(),
                    mask: "[EMAIL]".into(),
                }],
            ),
            None => (t.to_string(), Vec::new()),
        }
    };
    let rows = |guesses, masked| {
        action_examples(
            &steps,
            "file the invoice",
            ACTION_PROMPT,
            (guesses, masked, 10),
            "screen-actions",
            "s",
            &mask,
        )
    };
    let only = rows(false, false);
    assert_eq!(only.len(), 1, "reviewed, with an action, nothing masked");
    let r = &only[0].row;
    assert_eq!(r.kind, "computer.action");
    assert!(r.input.starts_with("Task: file the invoice\n"));
    assert_eq!(
        serde_json::from_str::<Value>(&r.output).ok(),
        Some(json!([{"type": "key", "keys": "cmd+s"}]))
    );
    assert_eq!(
        r.data["image"],
        json!(format!("images/{}.jpg", "ab".repeat(32)))
    );
    assert_eq!(rows(true, false).len(), 2, "guesses too when asked");
    let all = rows(true, true);
    assert_eq!(all.len(), 3);
    assert!(all[2].row.output.contains("[EMAIL]") && !all[2].row.pii.is_empty());
}

#[tokio::test(flavor = "multi_thread")]
async fn the_person_labels_the_task_reviews_steps_and_gets_rows() -> Result<()> {
    let d = dir("actions-review")?;
    let (home, api) = super::fixture(&d)?;
    let env = env_for(&api, &d);
    let r = recording(&api, 2)?;
    let st = api.store()?;
    let derived = DerivedStore::for_home(&home, &api.env);
    let memo = fusion_flow::memo::key("video.keyframes", 1, &json!({}), &BTreeMap::new(), "");
    let mut kids = Vec::new();
    for t in [1.0, 4.0] {
        let stored = derived.put(
            &memo,
            &format!("t{t}.jpg"),
            format!("\u{ff}\u{d8} at {t}").as_bytes(),
        )?;
        let mut k = NewDerivative::new(
            r.id,
            "keyframe",
            &format!("t={t:010.3}"),
            "video.keyframes@1",
        );
        k.t0 = Some(t);
        k.mime = Some("image/jpeg".into());
        k.file = Some(stored.file.clone());
        k.digest = Some(stored.digest.clone());
        kids.push((model::add_derivative(&st, &k)?, stored.digest));
    }
    // the model's guess for the pair, as video.actions keeps it
    let guess = outputs(
        &[(
            shot("t=000001.000", 1.0, PathBuf::from("a.jpg"), ""),
            shot("t=000004.000", 4.0, PathBuf::from("b.jpg"), ""),
            parse(
                &json!({"changed": "Saved", "app": "Numbers", "actions": [{"type": "click", "target": "Save"}]}),
            ),
        )],
        &json!({"executor": "llm:main/vl-1"}),
    );
    let g = &guess.derivatives[0];
    let mut a = NewDerivative::new(r.id, "actions", &g.key, "video.actions@1");
    a.t0 = g.t0;
    a.t1 = g.t1;
    a.parent_id = Some(kids[1].0);
    a.data = g.data.as_ref().map(pycompat::from_json);
    model::add_derivative(&st, &a)?;
    let id = format!("x{}", r.id);

    // no task yet: the dataset step says what to do
    let rows = crate::actions::ActionRows::for_tests();
    let no_task = run_step(
        &rows,
        &env,
        &r,
        json!({"dataset": "screen-actions"}),
        Values::new(),
        &Kept::default(),
    )
    .await;
    let said = no_task.err().map(|e| e.message).unwrap_or_default();
    assert!(said.contains("label this recording's task first"), "{said}");

    let (status, v) = call(
        &api,
        "PUT /api/resources/{id}/task",
        &[("id", &id)],
        json!({"task": "File the invoice"}),
    );
    assert_eq!(
        (status, v["task"].clone()),
        (200, json!("File the invoice"))
    );
    let (_, page) = call(
        &api,
        "GET /api/resources/{id}/actions",
        &[("id", &id)],
        Value::Null,
    );
    assert_eq!(page["task"], json!("File the invoice"));
    let p = &page["pairs"][0];
    assert_eq!(
        (
            p["reviewed"].clone(),
            p["final"]["items"][0]["label"].clone()
        ),
        (Value::Null, json!("click"))
    );
    assert!(
        p["from"]["url"]
            .as_str()
            .is_some_and(|u| u.ends_with(&format!("/derivatives/{}/file", kids[0].0)))
    );

    // the guess alone makes no row; the person's correction does
    let none = run_step(
        &rows,
        &env,
        &r,
        json!({"dataset": "screen-actions"}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(none.values["examples"].as_array().map(Vec::len), Some(0));
    let (status, _) = call(
        &api,
        "PUT /api/resources/{id}/actions/{key}",
        &[("id", &id), ("key", "t=000009.000")],
        json!({"actions": []}),
    );
    assert_eq!(status, 404, "no guess at that frame");
    let (status, v) = call(
        &api,
        "PUT /api/resources/{id}/actions/{key}",
        &[("id", &id), ("key", "t=000004.000")],
        json!({"changed": "Saved the invoice", "actions": [{"type": "key", "keys": "cmd+s"}]}),
    );
    assert_eq!(status, 200, "{v}");
    let (_, page) = call(
        &api,
        "GET /api/resources/{id}/actions",
        &[("id", &id)],
        Value::Null,
    );
    let p = &page["pairs"][0];
    assert_eq!(
        (
            p["final"]["items"][0]["keys"].clone(),
            p["inferred"]["items"][0]["label"].clone(),
            page["reviewed"].clone()
        ),
        (json!("cmd+s"), json!("click"), json!(1)),
        "the guess is kept beside the review"
    );
    let made = run_step(
        &rows,
        &env,
        &r,
        json!({"dataset": "screen-actions"}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let ex = made.values["examples"]
        .as_array()
        .cloned()
        .unwrap_or_default();
    assert_eq!(ex.len(), 1);
    let text = ex[0].to_string();
    assert!(
        text.contains("File the invoice") && text.contains("cmd+s") && text.contains(&kids[0].1),
        "{text}"
    );
    Ok(())
}
