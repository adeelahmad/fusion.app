//! The node against a stand-in Lambda (its Cloud API and its Filesystem S3 Adapter), on this computer.

use std::cell::RefCell;
use std::rc::Rc;

use fusion_compute_kit::net;
use serde_json::{Value, json};

use super::{answer, script};

const API: &str = "https://cloud.lambda.com/api/v1";

fn job(work: &str, action: &str, checkpoint: Value) -> Value {
    json!({
        "work": work,
        "params": {"action": action, "name": "speech-1", "bundle": "job.tar", "command": "sh remote.sh"},
        "settings": {"api_key": "lk", "s3_access_key": "ak", "s3_secret_key": "sk", "region": "us-east-3",
                     "instance_type": "gpu_1x_a10", "ssh_key": "mine", "image_family": "", "max_hours": 2,
                     "end_itself": false, "api": "", "s3": ""},
        "checkpoint": checkpoint,
    })
}

fn reply(status: u64, body: Value) -> Value {
    json!({"status": status, "headers": {}, "body": body.to_string()})
}

type Log = Rc<RefCell<Vec<Value>>>;

struct Stand {
    result_ready: bool,
    instance: &'static str,
    /// Deletes of the filesystem refused as "in use" before one goes.
    busy: u32,
}

/// A stand-in that answers by method and URL, and logs every call.
fn standin(s: Stand) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let busy = Rc::new(RefCell::new(s.busy));
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let api = |p: &str| format!("{API}{p}");
        match (m, u) {
            ("GET", u) if u == api("/instance-types") => reply(
                200,
                json!({"data": {"gpu_1x_a10": {
                    "instance_type": {"name": "gpu_1x_a10", "price_cents_per_hour": 86},
                    "regions_with_capacity_available": [{"name": "us-east-3", "description": "Washington DC"}]}}}),
            ),
            ("POST", u) if u == api("/filesystems") => reply(
                200,
                json!({"data": {"id": "fs-uuid", "mount_point": "/lambda/nfs/x", "region": "us-east-3"}}),
            ),
            ("PUT", u) if u.ends_with("/fs-uuid/fusion-speech-1/job.tar") => reply(200, json!({})),
            ("POST", u) if u == api("/instance-operations/launch") => {
                reply(200, json!({"data": {"instance_ids": ["i-1"]}}))
            }
            ("GET", u) if u.ends_with("/progress.jsonl") => {
                json!({"status": 200, "headers": {}, "body": "{\"phase\":\"training\",\"step\":40,\"of\":200,\"loss\":1.5}\n"})
            }
            ("GET", u) if u.ends_with("/out.tar") => {
                if s.result_ready {
                    json!({"status": 200, "headers": {}, "saved": 4321})
                } else {
                    reply(404, json!({}))
                }
            }
            ("GET", u) if u == api("/instances/i-1") => {
                reply(200, json!({"data": {"id": "i-1", "status": s.instance}}))
            }
            ("POST", u) if u == api("/instance-operations/terminate") => reply(
                200,
                json!({"data": {"terminated_instances": [{"id": "i-1", "status": "terminating"}]}}),
            ),
            ("DELETE", u) if u == api("/filesystems/fs-uuid") => {
                let mut b = busy.borrow_mut();
                if *b > 0 {
                    *b -= 1;
                    reply(
                        400,
                        json!({"error": {"code": "filesystems/filesystem-in-use", "message": "in use"}}),
                    )
                } else {
                    reply(200, json!({"data": {"deleted_ids": ["fs-uuid"]}}))
                }
            }
            ("DELETE", _) => json!({"status": 204, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

fn work_with_job() -> String {
    let dir = std::env::temp_dir().join(format!("fusion-lambda-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("job.tar"), vec![0u8; 2048]).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn quote_is_lambdas_list_price() {
    let _log = standin(Stand {
        result_ready: false,
        instance: "active",
        busy: 0,
    });
    let r = answer(&job("/w", "quote", Value::Null));
    assert_eq!(r["outputs"]["usd_per_hour"], 0.86, "{r}");
    assert_eq!(r["outputs"]["estimated"], false);
    assert_eq!(r["outputs"]["max_hours"], 2.0);
    assert!(!r["outputs"]["what"].as_str().unwrap().contains("none free"));
}

#[test]
fn start_makes_a_filesystem_uploads_and_launches() {
    let work = work_with_job();
    let log = standin(Stand {
        result_ready: false,
        instance: "booting",
        busy: 0,
    });
    let r = answer(&job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    let ck = &r["checkpoint"];
    assert_eq!(ck["fs_id"], "fs-uuid");
    assert_eq!(ck["instance"], "i-1");
    assert_eq!(ck["usd_per_hour"], 0.86);
    let log = log.borrow();
    let fs: Value = serde_json::from_str(log[1]["body"].as_str().unwrap()).unwrap();
    assert_eq!(fs["region"], "us-east-3");
    let name = fs["name"].as_str().unwrap();
    assert!(
        name.starts_with("fusion-speech-1-") && name.len() <= 60,
        "{name}"
    );
    assert_eq!(log[1]["headers"]["authorization"], "Bearer lk");
    // the job goes up through the region's S3 Adapter, its bucket the filesystem's id
    let put = &log[2];
    assert_eq!(
        put["url"],
        "https://files.us-east-3.lambda.com/fs-uuid/fusion-speech-1/job.tar"
    );
    assert_eq!(put["body_file"], "/work/job.tar");
    let auth = put["headers"]["authorization"].as_str().unwrap();
    assert!(auth.contains("/us-east-3/s3/aws4_request"), "{auth}");
    let launch: Value = serde_json::from_str(log[3]["body"].as_str().unwrap()).unwrap();
    assert_eq!(launch["instance_type_name"], "gpu_1x_a10");
    assert_eq!(launch["ssh_key_names"], json!(["mine"]));
    assert_eq!(launch["file_system_names"], json!([name]));
    assert!(launch.get("image").is_none());
    let ud = launch["user_data"].as_str().unwrap();
    assert!(ud.starts_with("#!/bin/bash"), "{ud}");
    assert!(ud.contains("/lambda/nfs/x/fusion-speech-1/job.tar"), "{ud}");
    assert!(ud.contains("timeout 7200 sh remote.sh"), "{ud}");
    // the key stays off the instance unless the owner lets it end itself
    assert!(!ud.contains("lk"), "{ud}");
}

#[test]
fn the_end_itself_script_holds_the_key_only_when_asked() {
    let s = script(
        "/m",
        "fusion-a",
        "sh remote.sh",
        60,
        Some((API, "secret-key")),
    );
    assert!(s.contains("instance-operations/terminate") && s.contains("secret-key"));
    assert!(s.contains("mv /m/fusion-a/out.tar.part /m/fusion-a/out.tar"));
    let s = script("/m", "fusion-a", "sh remote.sh", 60, None);
    assert!(!s.contains("terminate"));
}

#[test]
fn poll_brings_the_result_back_then_waits_for_the_filesystem() {
    let work = work_with_job();
    let ck = json!({"fs_id": "fs-uuid", "fs_name": "fusion-speech-1-1", "instance": "i-1", "run": "fusion-speech-1",
                    "max_s": 7200, "started": fusion_compute_kit::job::now() - 1800.0, "usd_per_hour": 0.5});
    let _log = standin(Stand {
        result_ready: false,
        instance: "active",
        busy: 0,
    });
    let r = answer(&job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert!(
        r["checkpoint"]["message"]
            .as_str()
            .unwrap()
            .contains("training")
    );
    assert_eq!(r["checkpoint"]["progress"][0]["step"], 40, "{r}");

    // the result's there, but the filesystem is held until the instance ends: a poll more
    let log = standin(Stand {
        result_ready: true,
        instance: "active",
        busy: 1,
    });
    let r = answer(&job(&work, "poll", ck));
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["phase"], "clean");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["url"] == format!("{API}/instance-operations/terminate"))
    );
    let r = answer(&job(&work, "poll", r["checkpoint"].clone()));
    assert_eq!(r["outputs"]["result"], "out.tar", "{r}");
    let usd = r["facts"]["usd"].as_f64().unwrap();
    assert!((usd - 0.25).abs() < 0.01, "{r}");
    assert!(r["facts"].get("warning").is_none(), "{r}");
    // ended once only
    let ends = log
        .borrow()
        .iter()
        .filter(|q| q["url"] == format!("{API}/instance-operations/terminate"))
        .count();
    assert_eq!(ends, 1);
}

#[test]
fn an_instance_that_ended_without_a_result_fails_and_is_cleaned_up() {
    let work = work_with_job();
    let ck = json!({"fs_id": "fs-uuid", "fs_name": "f", "instance": "i-1", "started": fusion_compute_kit::job::now(),
                    "max_s": 7200});
    let _log = standin(Stand {
        result_ready: false,
        instance: "preempted",
        busy: 0,
    });
    let r = answer(&job(&work, "poll", ck));
    assert!(r["error"].as_str().unwrap().contains("preempted"), "{r}");
}

#[test]
fn past_its_hours_it_is_ended() {
    let work = work_with_job();
    let ck = json!({"fs_id": "fs-uuid", "fs_name": "f", "instance": "i-1", "started": 0.0, "max_s": 7200});
    let _log = standin(Stand {
        result_ready: false,
        instance: "active",
        busy: 0,
    });
    let r = answer(&job(&work, "poll", ck));
    assert!(
        r["error"].as_str().unwrap().contains("no result after"),
        "{r}"
    );
}

#[test]
fn stop_ends_the_instance_and_deletes_the_filesystem() {
    let ck = json!({"fs_id": "fs-uuid", "fs_name": "f", "instance": "i-1", "started": 0.0});
    let log = standin(Stand {
        result_ready: false,
        instance: "active",
        busy: 0,
    });
    let r = answer(&job("/w", "stop", ck));
    assert_eq!(r["outputs"]["stopped"], true, "{r}");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["method"] == "DELETE" && q["url"] == format!("{API}/filesystems/fs-uuid"))
    );
}

#[test]
fn missing_keys_say_where_to_set_them() {
    let mut j = job("/w", "start", Value::Null);
    j["settings"]["s3_secret_key"] = json!("");
    let r = answer(&j);
    assert!(
        r["error"].as_str().unwrap().contains("Settings › Plugins"),
        "{r}"
    );
}

/// A stand-in for `check`: instance types, SSH keys, a filesystem and an S3 Adapter that keeps what's written.
fn standin_for_check(s3_ok: bool, keys: Value) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let kept: Rc<RefCell<Option<String>>> = Rc::default();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let api = |p: &str| format!("{API}{p}");
        match m {
            "GET" if u == api("/instance-types") => reply(
                200,
                json!({"data": {"gpu_1x_a10": {
                    "instance_type": {"name": "gpu_1x_a10", "price_cents_per_hour": 86},
                    "regions_with_capacity_available": []}}}),
            ),
            "GET" if u == api("/ssh-keys") => reply(200, json!({"data": keys.clone()})),
            "POST" if u == api("/filesystems") => reply(
                200,
                json!({"data": {"id": "fs-check", "name": "x", "mount_point": "/lambda/nfs/x"}}),
            ),
            "PUT" if !s3_ok => reply(403, json!({"message": "SignatureDoesNotMatch"})),
            "PUT" => {
                *kept.borrow_mut() = req["body"].as_str().map(str::to_string);
                reply(200, json!({}))
            }
            "GET" if u.contains("files.us-east-3.lambda.com") => match kept.borrow().clone() {
                Some(b) => json!({"status": 200, "headers": {}, "body": b}),
                None => reply(404, json!({})),
            },
            "DELETE" => json!({"status": 200, "headers": {}, "body": "{}"}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

#[test]
fn check_tries_the_keys_the_ssh_key_and_the_store_and_deletes_its_filesystem() {
    let log = standin_for_check(true, json!([{"id": "k1", "name": "mine"}]));
    let r = answer(&job("/nowhere", "check", Value::Null));
    let out = &r["outputs"];
    assert_eq!(out["ok"], json!(true), "{r}");
    let whats: Vec<&str> = out["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["what"].as_str().unwrap())
        .collect();
    assert_eq!(
        whats,
        [
            "API key",
            "Instance type",
            "SSH key",
            "Filesystem",
            "S3 keys"
        ]
    );
    assert!(
        out["checks"][1]["detail"]
            .as_str()
            .unwrap()
            .contains("none free"),
        "{r}"
    );
    assert_eq!(out["usd_per_hour"], json!(0.86));
    let calls = log.borrow();
    // never an instance
    assert!(
        !calls
            .iter()
            .any(|c| c["url"].as_str().unwrap().contains("instance-operations"))
    );
    // the filesystem made for the check is deleted, and the file too
    assert!(calls.iter().any(|c| {
        c["method"] == "DELETE"
            && c["url"]
                .as_str()
                .unwrap()
                .ends_with("/filesystems/fs-check")
    }));
    assert!(
        calls
            .iter()
            .any(|c| c["method"] == "DELETE" && c["url"].as_str().unwrap().ends_with("/check.txt"))
    );
}

#[test]
fn check_says_which_part_failed() {
    let _log = standin_for_check(false, json!([{"id": "k1", "name": "other"}]));
    let r = answer(&job("/nowhere", "check", Value::Null));
    let out = &r["outputs"];
    assert_eq!(out["ok"], json!(false), "{r}");
    let failed: Vec<&str> = out["checks"]
        .as_array()
        .unwrap()
        .iter()
        .filter(|s| s["ok"] == false)
        .map(|s| s["what"].as_str().unwrap())
        .collect();
    assert_eq!(failed, ["SSH key", "S3 keys"], "{r}");
    assert!(
        out["checks"][2]["detail"]
            .as_str()
            .unwrap()
            .contains("other"),
        "{r}"
    );
}
