//! The node against a stand-in OpenAI-compatible server, on this computer.

use std::cell::RefCell;
use std::rc::Rc;

use fusion_compute_kit::net;
use serde_json::{Value, json};

use super::answer;

fn job(work: &str, action: &str, checkpoint: Value) -> Value {
    json!({
        "work": work,
        "params": {"action": action, "name": "chat-1", "train": "train.jsonl", "validation": "validation.jsonl",
                   "suffix": "work tech", "epochs": 2, "tokens": 100000},
        "settings": {"api_key": "sk-test", "base_url": "https://api.openai.com/v1", "auth": "bearer",
                     "model": "gpt-4.1-mini-2025-04-14", "usd_per_million": 0, "extra": "", "max_hours": 24},
        "checkpoint": checkpoint,
    })
}

fn reply(status: u64, body: Value) -> Value {
    json!({"status": status, "headers": {}, "body": body.to_string()})
}

type Log = Rc<RefCell<Vec<Value>>>;

fn standin(job_status: &'static str, work: Option<String>) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let files = Rc::new(RefCell::new(0));
    net::fake(move |req| {
        let mut seen = req.clone();
        // what the multipart file held, while it's there
        if let (Some(w), Some(f)) = (&work, req["body_file"].as_str()) {
            let p = format!("{w}/{}", f.trim_start_matches("/work/"));
            seen["sent"] = json!(String::from_utf8_lossy(
                &std::fs::read(p).unwrap_or_default()
            ));
        }
        l.borrow_mut().push(seen);
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let base = "https://api.openai.com/v1";
        match (m, u.strip_prefix(base).unwrap_or(u)) {
            ("POST", "/files") => {
                *files.borrow_mut() += 1;
                reply(
                    200,
                    json!({"id": format!("file-{}", files.borrow()), "purpose": "fine-tune"}),
                )
            }
            ("POST", "/fine_tuning/jobs") => {
                reply(200, json!({"id": "ftjob-1", "status": "validating_files"}))
            }
            ("GET", "/fine_tuning/jobs/ftjob-1") => reply(
                200,
                json!({"id": "ftjob-1", "status": job_status, "model": "gpt-4.1-mini-2025-04-14",
                       "fine_tuned_model": if job_status == "succeeded" { json!("ft:gpt-4.1-mini:org:work-tech:abc") } else { Value::Null },
                       "trained_tokens": if job_status == "running" { Value::Null } else { json!(200000) },
                       "error": if job_status == "failed" { json!({"code": "invalid_training_file", "message": "line 3 has no assistant message"}) } else { Value::Null }}),
            ),
            ("POST", "/fine_tuning/jobs/ftjob-1/cancel") => {
                reply(200, json!({"id": "ftjob-1", "status": "cancelled"}))
            }
            ("DELETE", p) if p.starts_with("/files/") => reply(200, json!({"deleted": true})),
            _ => reply(
                500,
                json!({"error": {"message": format!("unexpected {m} {u}")}}),
            ),
        }
    });
    log
}

fn work_with(lines: usize) -> String {
    let dir =
        std::env::temp_dir().join(format!("fusion-openai-test-{}-{lines}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let row = r#"{"messages":[{"role":"user","content":"q"},{"role":"assistant","content":"a"}]}"#;
    let text: String = (0..lines).map(|_| format!("{row}\n")).collect();
    std::fs::write(dir.join("train.jsonl"), &text).unwrap();
    std::fs::write(dir.join("validation.jsonl"), row).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn quote_counts_tokens_epochs_and_the_price() {
    let r = answer(&job("/w", "quote", Value::Null));
    // 100 000 tokens × 2 epochs at $5/M
    assert_eq!(r["outputs"]["usd"], 1.0, "{r}");
    assert_eq!(r["outputs"]["estimated"], true);
    let mut j = job("/w", "quote", Value::Null);
    j["settings"]["model"] = json!("some-local-model");
    let r = answer(&j);
    assert!(
        r["error"].as_str().unwrap().contains("Training price"),
        "{r}"
    );
    j["settings"]["usd_per_million"] = json!(2.0);
    let r = answer(&j);
    assert_eq!(r["outputs"]["usd"], 0.4);
    assert_eq!(r["outputs"]["estimated"], false);
}

#[test]
fn start_uploads_both_files_and_starts_a_supervised_job() {
    let work = work_with(12);
    let log = standin("running", Some(work.clone()));
    let r = answer(&job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["job"], "ftjob-1");
    assert_eq!(r["checkpoint"]["files"], json!(["file-1", "file-2"]));
    let log = log.borrow();
    let up = &log[0];
    assert_eq!(up["headers"]["authorization"], "Bearer sk-test");
    let ct = up["headers"]["content-type"].as_str().unwrap();
    let boundary = ct.strip_prefix("multipart/form-data; boundary=").unwrap();
    let sent = up["sent"].as_str().unwrap();
    assert!(sent.starts_with(&format!("--{boundary}\r\n")), "{sent}");
    assert!(sent.contains("name=\"purpose\"\r\n\r\nfine-tune\r\n"));
    assert!(sent.contains("filename=\"train.jsonl\""));
    assert!(sent.ends_with(&format!("\r\n--{boundary}--\r\n")));
    // the form file is gone once sent
    assert!(!std::path::Path::new(&format!("{work}/train.jsonl.form")).exists());
    let body: Value = serde_json::from_str(log[2]["body"].as_str().unwrap()).unwrap();
    assert_eq!(body["model"], "gpt-4.1-mini-2025-04-14");
    assert_eq!(body["training_file"], "file-1");
    assert_eq!(body["validation_file"], "file-2");
    assert_eq!(body["suffix"], "work-tech");
    assert_eq!(body["method"]["type"], "supervised");
    assert_eq!(
        body["method"]["supervised"]["hyperparameters"]["n_epochs"],
        2
    );
}

#[test]
fn azure_style_keys_and_extra_json() {
    let work = work_with(10);
    let log = standin("running", None);
    let mut j = job(&work, "start", Value::Null);
    j["settings"]["auth"] = json!("api-key");
    j["settings"]["extra"] = json!(r#"{"trainingType": "GlobalStandard"}"#);
    let r = answer(&j);
    assert_eq!(r["pending"], true, "{r}");
    let log = log.borrow();
    assert_eq!(log[0]["headers"]["api-key"], "sk-test");
    assert!(log[0]["headers"].get("authorization").is_none());
    let body: Value = serde_json::from_str(log[2]["body"].as_str().unwrap()).unwrap();
    assert_eq!(body["trainingType"], "GlobalStandard");
}

#[test]
fn too_few_examples_are_refused_before_anything_leaves() {
    let work = work_with(3);
    let log = standin("running", None);
    let r = answer(&job(&work, "start", Value::Null));
    assert!(r["error"].as_str().unwrap().contains("at least 10"), "{r}");
    assert!(log.borrow().is_empty());
}

#[test]
fn poll_gives_the_model_and_deletes_the_files() {
    let work = work_with(10);
    let ck = json!({"job": "ftjob-1", "files": ["file-1", "file-2"], "started": fusion_compute_kit::job::now(),
                    "max_s": 86400});
    let _log = standin("running", None);
    let r = answer(&job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert!(
        r["checkpoint"]["message"]
            .as_str()
            .unwrap()
            .contains("fine-tuning")
    );

    let log = standin("succeeded", None);
    let r = answer(&job(&work, "poll", ck));
    assert_eq!(r["outputs"]["result"], "model.json", "{r}");
    assert_eq!(r["facts"]["model"], "ft:gpt-4.1-mini:org:work-tech:abc");
    // 200 000 tokens at $5/M
    assert_eq!(r["facts"]["usd"], 1.0);
    let m: Value =
        serde_json::from_str(&std::fs::read_to_string(format!("{work}/model.json")).unwrap())
            .unwrap();
    assert_eq!(m["model"], "ft:gpt-4.1-mini:org:work-tech:abc");
    let deleted = log
        .borrow()
        .iter()
        .filter(|q| q["method"] == "DELETE")
        .count();
    assert_eq!(deleted, 2);
}

#[test]
fn a_failed_job_says_why() {
    let ck =
        json!({"job": "ftjob-1", "files": ["file-1"], "started": fusion_compute_kit::job::now()});
    let _log = standin("failed", None);
    let r = answer(&job("/w", "poll", ck));
    let e = r["error"].as_str().unwrap();
    assert!(e.contains("no assistant message"), "{e}");
}

#[test]
fn stop_cancels_and_deletes() {
    let log = standin("running", None);
    let r = answer(&job(
        "/w",
        "stop",
        json!({"job": "ftjob-1", "files": ["file-1"]}),
    ));
    assert_eq!(r["outputs"]["stopped"], true, "{r}");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["url"].as_str().unwrap().ends_with("/ftjob-1/cancel"))
    );
}
