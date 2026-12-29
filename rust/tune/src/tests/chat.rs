//! A chat model fine-tuned on a frozen dataset version through a stand-in fine-tuning plugin (ADR-041 amended
//! 2026-12-07): the version's rows as chat JSON Lines, the price asked and the budget checked, the job followed
//! to the model it made, what it cost written once.

use std::path::Path;
use std::sync::{Mutex, PoisonError};

use fusion_datasets::rows::{At, Example, Row, Trace};
use fusion_datasets::store::{self, Freeze, Origin};
use serde_json::{Value, json};

use super::{call, fixture};

static ASKED: Mutex<Vec<(String, Value)>> = Mutex::new(Vec::new());
static SPENT: Mutex<Vec<(String, f64)>> = Mutex::new(Vec::new());
static LEFT: Mutex<f64> = Mutex::new(100.0);

fn fake_plugin(
    _plugin: &str,
    _node: &str,
    params: Value,
    checkpoint: Option<Value>,
    work: &Path,
) -> Result<Value, String> {
    let action = params["action"].as_str().unwrap_or("").to_string();
    if action == "start" {
        // the files the plugin would upload, as they are when it's called
        let train = std::fs::read_to_string(work.join("train.jsonl")).unwrap_or_default();
        let validation = std::fs::read_to_string(work.join("validation.jsonl")).unwrap_or_default();
        ASKED.lock().unwrap_or_else(PoisonError::into_inner).push((
            "files".into(),
            json!({"train": train, "validation": validation}),
        ));
    }
    ASKED
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((action.clone(), checkpoint.clone().unwrap_or(Value::Null)));
    Ok(match action.as_str() {
        "quote" => {
            json!({"outputs": {"usd": params["tokens"].as_f64().unwrap_or(0.0) / 100.0, "usd_per_hour": 0,
                                      "estimated": true, "what": "stand-in"}})
        }
        "start" => json!({"pending": true, "retry_after_s": 1,
                          "checkpoint": {"job": "ft-1", "files": ["f1"], "message": "queued"}}),
        "poll" => {
            std::fs::write(
                work.join("model.json"),
                json!({"model": "ft:base:me:x:1", "job": "ft-1"}).to_string(),
            )
            .map_err(|e| e.to_string())?;
            json!({"outputs": {"result": "model.json"}, "facts": {"usd": 0.4, "model": "ft:base:me:x:1"}})
        }
        _ => json!({"outputs": {"stopped": true}}),
    })
}

fn fake_list() -> Vec<Value> {
    vec![json!({"id": "standin", "node": "finetune", "name": "Stand-in"})]
}

fn fake_check(_run: &str, _plugin: &str, usd: f64) -> Result<(), String> {
    let left = *LEFT.lock().unwrap_or_else(PoisonError::into_inner);
    if usd > left {
        Err(format!("this month's AI budget has ${left:.2} left"))
    } else {
        Ok(())
    }
}

fn fake_record(run: &str, _plugin: &str, _what: &str, usd: f64) {
    SPENT
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push((run.to_string(), usd));
}

/// A frozen version 1 of `work-tech-qa`: 12 train rows, 2 validation, 3 test (invented).
fn frozen(st: &fusion_catalogue::Store) {
    let mut ex = Vec::new();
    for (i, split) in (0..17).map(|i| {
        (
            i,
            match i {
                0..12 => "train",
                12..14 => "validation",
                _ => "test",
            },
        )
    }) {
        let mut e = Example::new(
            Row::new(
                "qa",
                format!("How do I restart service {i}?"),
                format!("Run the restart script for service {i}."),
            ),
            At::default(),
            Trace::default(),
            Some("work-tech-qa".into()),
        );
        e.split = Some(split.into());
        ex.push(e);
    }
    let resource = fusion_resources::model::for_media(st, 2).unwrap();
    let origin = Origin {
        resource_id: resource,
        media_id: Some(2),
        run: None,
        flow: None,
    };
    store::stage(st, "work-tech-qa", &ex, &origin, store::KEPT).unwrap();
    let d = store::find(st, "work-tech-qa").unwrap().unwrap();
    let v = store::version(st, d.id, 1).unwrap().unwrap();
    assert!(matches!(
        store::freeze(st, &v, false).unwrap(),
        Freeze::Frozen { .. }
    ));
}

fn settled(api: &std::sync::Arc<fusion_reads::api::Api>, name: &str) -> Value {
    for _ in 0..100 {
        let (_, v) = call(
            api,
            "GET /api/tune/chat/runs/{name}",
            &[("name", name)],
            &[],
            "",
        );
        if v["state"] != "running" {
            return v;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    panic!("{name} is still running");
}

#[test]
fn a_chat_model_is_fine_tuned_on_a_frozen_version() {
    let h = fixture("chat").unwrap();
    crate::chat::set_list(fake_list);
    crate::chat::set_hooks(fake_plugin, Some((fake_check, fake_record)));
    let st = h.api.store().unwrap();
    frozen(&st);
    let (_, v) = call(&h.api, "GET /api/tune/chat", &[], &[], "");
    assert_eq!(v["places"][0]["where"], json!("plugin:standin"), "{v}");

    // the price first: nothing made
    let (code, v) = call(
        &h.api,
        "POST /api/tune/chat/train",
        &[],
        &[],
        r#"{"dataset": "work-tech-qa", "version": 1, "quote": true}"#,
    );
    assert_eq!(code, 200, "{v}");
    assert_eq!(
        (v["train"].clone(), v["validation"].clone()),
        (json!(12), json!(2)),
        "{v}"
    );
    let tokens = v["tokens"].as_f64().unwrap();
    assert!(tokens > 100.0, "{v}");
    assert_eq!(v["quote"]["max_usd"], json!(tokens / 100.0));
    assert!(crate::chat::list(&h.home()).is_empty());

    // over the budget: refused before anything leaves
    *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = 0.5;
    let (code, v) = call(
        &h.api,
        "POST /api/tune/chat/train",
        &[],
        &[],
        r#"{"dataset": "work-tech-qa", "version": 1, "name": "too-dear"}"#,
    );
    assert_eq!(code, 400, "{v}");
    assert!(v.to_string().contains("may cost up to"), "{v}");
    assert!(crate::chat::read(&h.home(), "too-dear").is_none());
    *LEFT.lock().unwrap_or_else(PoisonError::into_inner) = 100.0;

    ASKED.lock().unwrap_or_else(PoisonError::into_inner).clear();
    let (code, v) = call(
        &h.api,
        "POST /api/tune/chat/train",
        &[],
        &[],
        r#"{"dataset": "work-tech-qa", "version": 1, "name": "first", "epochs": 2, "system": "Answer as me."}"#,
    );
    assert_eq!(code, 200, "{v}");
    let r = settled(&h.api, "first");
    assert_eq!(r["state"], json!("done"), "{r}");
    assert_eq!(r["model"], json!("ft:base:me:x:1"));
    assert_eq!(r["spent"], json!(0.4));
    assert_eq!(
        SPENT
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .as_slice(),
        [("first".to_string(), 0.4)]
    );
    let asked = ASKED.lock().unwrap_or_else(PoisonError::into_inner).clone();
    let actions: Vec<&str> = asked.iter().map(|a| a.0.as_str()).collect();
    assert_eq!(actions, ["quote", "files", "start", "poll"]);
    // the poll carries the start's checkpoint
    assert_eq!(asked[3].1["job"], json!("ft-1"));
    // the train and validation rows as chat messages; the test rows stay home
    let train = asked[1].1["train"].as_str().unwrap();
    assert_eq!(train.lines().count(), 12);
    let first: Value = serde_json::from_str(train.lines().next().unwrap()).unwrap();
    assert_eq!(
        first["messages"][0],
        json!({"role": "system", "content": "Answer as me."})
    );
    assert_eq!(first["messages"][1]["role"], json!("user"));
    assert_eq!(first["messages"][2]["role"], json!("assistant"));
    assert_eq!(
        asked[1].1["validation"].as_str().unwrap().lines().count(),
        2
    );
    assert!(!train.contains("service 15") && !train.contains("service 16"));
    // the local copies are gone once it's done
    assert!(
        !crate::chat::dir(&h.home())
            .join("first/remote/train.jsonl")
            .exists()
    );
    assert_eq!(
        crate::chat::latest_model(&h.home(), "work-tech-qa").map(|m| m.0),
        Some("ft:base:me:x:1".to_string())
    );

    // a version that isn't there, a name taken
    let (code, _) = call(
        &h.api,
        "POST /api/tune/chat/train",
        &[],
        &[],
        r#"{"dataset": "work-tech-qa", "version": 9}"#,
    );
    assert_eq!(code, 404);
    let (code, _) = call(
        &h.api,
        "POST /api/tune/chat/train",
        &[],
        &[],
        r#"{"dataset": "work-tech-qa", "version": 1, "name": "first"}"#,
    );
    assert_eq!(code, 409);
}

/// The demo's frozen dataset ("Demo: meeting Q&A", put in by the demo's seeders) is one the chat fine-tune takes at
/// once: its train and validation rows written as chat JSON Lines, its test rows left out.
#[test]
fn the_demo_dataset_is_ready_for_a_chat_fine_tune() -> fusion_config::Result<()> {
    let h = fixture("chat-demo")?;
    let home = h.home();
    fusion_datasets::demo::seed(&home)?;
    let st = h.api.store()?;
    let to = home.join("chat-demo-files");
    let (train, validation, tokens, digest) =
        crate::chat::write_files(&st, &home, fusion_datasets::demo::SLUG, 1, "", &to)?;
    assert_eq!((train, validation), (42, 9));
    assert!(tokens > 0 && !digest.is_empty());
    let lines = fusion_crypt::door::read_to_string(to.join("train.jsonl")).unwrap_or_default();
    let first: Value =
        serde_json::from_str(lines.lines().next().unwrap_or("{}")).unwrap_or_default();
    assert_eq!(first["messages"][0]["role"], "user");
    assert_eq!(first["messages"][1]["role"], "assistant");
    Ok(())
}
