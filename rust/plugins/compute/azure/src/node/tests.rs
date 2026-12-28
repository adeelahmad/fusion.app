//! The node against a stand-in Azure (sign-in, Azure ML's API, blob storage and the price list), on this computer.

use std::cell::RefCell;
use std::rc::Rc;

use fusion_compute_kit::net;
use serde_json::{Value, json};

use super::{answer, base64, http_date};

const WS: &str = "https://management.azure.com/subscriptions/sub/resourceGroups/rg/providers/Microsoft.MachineLearningServices/workspaces/ws";
const BLOB: &str = "https://acct.blob.core.windows.net/azureml-blobstore-x/fusion/speech-1";

fn job(work: &str, action: &str, checkpoint: Value) -> Value {
    json!({
        "work": work,
        "params": {"action": action, "name": "speech-1", "bundle": "job.tar", "command": "sh remote.sh"},
        "settings": {"tenant_id": "t", "client_id": "c", "client_secret": "s3cret", "subscription_id": "sub",
                     "resource_group": "rg", "workspace": "ws", "datastore": "workspaceblobstore",
                     "instance_type": "Standard_NC4as_T4_v3", "compute": "", "image": "img:1", "region": "eastus",
                     "usd_per_hour": 0, "max_hours": 2, "api_version": "2025-09-01"},
        "checkpoint": checkpoint,
    })
}

fn reply(status: u64, body: Value) -> Value {
    json!({"status": status, "headers": {}, "body": body.to_string()})
}

type Log = Rc<RefCell<Vec<Value>>>;

fn standin(job_status: &'static str) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let path = u.split('?').next().unwrap_or("");
        match (m, path) {
            ("POST", "https://login.microsoftonline.com/t/oauth2/v2.0/token") => {
                let scope = if req["body"].as_str().unwrap_or("").contains("storage") {
                    "st"
                } else {
                    "mg"
                };
                reply(
                    200,
                    json!({"token_type": "Bearer", "access_token": format!("tok-{scope}")}),
                )
            }
            ("GET", p) if p == format!("{WS}/datastores/workspaceblobstore") => reply(
                200,
                json!({"properties": {"accountName": "acct", "containerName": "azureml-blobstore-x",
                                      "endpoint": "core.windows.net", "datastoreType": "AzureBlob"}}),
            ),
            ("GET", "https://prices.azure.com/api/retail/prices") => reply(
                200,
                json!({"Items": [
                    {"unitPrice": 0.21, "skuName": "NC4as T4 v3 Spot", "productName": "NCasT4_v3 Series"},
                    {"unitPrice": 0.75, "skuName": "NC4as T4 v3", "productName": "NCasT4_v3 Series Windows"},
                    {"unitPrice": 0.526, "skuName": "NC4as T4 v3", "productName": "NCasT4_v3 Series"}]}),
            ),
            ("PUT", p) if p == format!("{BLOB}/job.tar") => reply(201, json!({})),
            ("PUT", p) if p.starts_with(&format!("{WS}/environments/fusion-train/versions/")) => {
                reply(201, json!({}))
            }
            ("PUT", p) if p.starts_with(&format!("{WS}/jobs/")) => reply(201, json!({})),
            ("GET", p) if p.starts_with(&format!("{WS}/jobs/")) => {
                reply(200, json!({"properties": {"status": job_status}}))
            }
            ("POST", p) if p.ends_with("/cancel") => reply(202, json!({})),
            ("GET", p) if p == format!("{BLOB}/out/progress.jsonl") => {
                json!({"status": 200, "headers": {}, "body": "{\"phase\":\"training\",\"step\":40,\"of\":200,\"loss\":1.5}\n"})
            }
            ("GET", p) if p == format!("{BLOB}/out/out.tar") => {
                json!({"status": 200, "headers": {}, "saved": 999})
            }
            ("DELETE", _) => json!({"status": 202, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

fn work_with_job() -> String {
    let dir = std::env::temp_dir().join(format!("fusion-azure-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("job.tar"), vec![0u8; 2048]).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn dates_and_block_ids() {
    assert_eq!(http_date(784_111_777), "Sun, 06 Nov 1994 08:49:37 GMT");
    assert_eq!(http_date(1_796_601_600), "Mon, 07 Dec 2026 00:00:00 GMT");
    assert_eq!(base64(b"000001"), "MDAwMDAx");
    assert_eq!(base64(b"ab"), "YWI=");
}

#[test]
fn quote_is_the_cheapest_linux_list_price() {
    let log = standin("Running");
    let r = answer(&job("/w", "quote", Value::Null));
    assert_eq!(r["outputs"]["usd_per_hour"], 0.526, "{r}");
    assert_eq!(r["outputs"]["estimated"], true);
    let url = log.borrow()[0]["url"].as_str().unwrap().to_string();
    assert!(
        url.contains("armSkuName%20eq%20%27Standard_NC4as_T4_v3%27"),
        "{url}"
    );
    // the owner's own price wins and isn't an estimate
    let mut j = job("/w", "quote", Value::Null);
    j["settings"]["usd_per_hour"] = json!(0.9);
    let r = answer(&j);
    assert_eq!(r["outputs"]["usd_per_hour"], 0.9);
    assert_eq!(r["outputs"]["estimated"], false);
}

#[test]
fn start_signs_in_uploads_and_starts_a_command_job() {
    let work = work_with_job();
    let log = standin("Queued");
    let r = answer(&job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["usd_per_hour"], 0.526);
    let log = log.borrow();
    let token = &log[0];
    assert_eq!(
        token["headers"]["content-type"],
        "application/x-www-form-urlencoded"
    );
    let form = token["body"].as_str().unwrap();
    assert!(
        form.contains("grant_type=client_credentials") && form.contains("client_secret=s3cret")
    );
    assert!(
        form.contains("scope=https%3A%2F%2Fmanagement.azure.com%2F.default"),
        "{form}"
    );
    let put = log
        .iter()
        .find(|q| q["url"] == format!("{BLOB}/job.tar"))
        .unwrap();
    assert_eq!(put["headers"]["authorization"], "Bearer tok-st");
    assert_eq!(put["headers"]["x-ms-blob-type"], "BlockBlob");
    assert_eq!(put["body_file"], "/work/job.tar");
    assert!(
        put["headers"]["x-ms-date"]
            .as_str()
            .unwrap()
            .ends_with("GMT")
    );
    let env = log
        .iter()
        .find(|q| q["url"].as_str().unwrap().contains("/environments/"))
        .unwrap();
    let e: Value = serde_json::from_str(env["body"].as_str().unwrap()).unwrap();
    assert_eq!(e["properties"]["image"], "img:1");
    let jp = log
        .iter()
        .find(|q| q["method"] == "PUT" && q["url"].as_str().unwrap().contains("/jobs/"))
        .unwrap();
    assert!(
        jp["url"]
            .as_str()
            .unwrap()
            .ends_with("?api-version=2025-09-01")
    );
    assert_eq!(jp["headers"]["authorization"], "Bearer tok-mg");
    let p: Value = serde_json::from_str(jp["body"].as_str().unwrap()).unwrap();
    let p = &p["properties"];
    assert_eq!(p["jobType"], "Command");
    assert_eq!(p["resources"]["instanceType"], "Standard_NC4as_T4_v3");
    assert!(p.get("computeId").is_none());
    assert_eq!(p["limits"]["timeout"], "PT7200S");
    assert_eq!(
        p["inputs"]["job"]["uri"],
        "azureml://datastores/workspaceblobstore/paths/fusion/speech-1/job.tar"
    );
    assert!(
        p["environmentId"]
            .as_str()
            .unwrap()
            .starts_with("/subscriptions/sub/")
    );
    let cmd = p["command"].as_str().unwrap();
    assert!(cmd.contains("tar -xf ${{inputs.job}}"), "{cmd}");
    assert!(
        cmd.contains(
            "FUSION_RESULT=${{outputs.result}}/out.tar FUSION_PROGRESS=${{outputs.result}}/progress.jsonl FUSION_MAX_SECONDS=7200 sh remote.sh"
        ),
        "{cmd}"
    );
}

#[test]
fn a_cluster_replaces_serverless() {
    let work = work_with_job();
    let log = standin("Queued");
    let mut j = job(&work, "start", Value::Null);
    j["settings"]["compute"] = json!("gpu-cluster");
    let r = answer(&j);
    assert_eq!(r["pending"], true, "{r}");
    let log = log.borrow();
    let jp = log
        .iter()
        .find(|q| q["method"] == "PUT" && q["url"].as_str().unwrap().contains("/jobs/"))
        .unwrap();
    let p: Value = serde_json::from_str(jp["body"].as_str().unwrap()).unwrap();
    assert!(
        p["properties"]["computeId"]
            .as_str()
            .unwrap()
            .ends_with("/computes/gpu-cluster")
    );
    assert!(p["properties"]["resources"].get("instanceType").is_none());
}

#[test]
fn poll_waits_then_brings_the_result_back_and_deletes_the_blobs() {
    let work = work_with_job();
    let ck = json!({"job": "fusion-speech-1-1", "started": fusion_compute_kit::job::now() - 3600.0,
                    "usd_per_hour": 0.5});
    let _log = standin("Running");
    let r = answer(&job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert!(
        r["checkpoint"]["message"]
            .as_str()
            .unwrap()
            .contains("training on Azure")
    );
    assert_eq!(r["checkpoint"]["progress"][0]["step"], 40, "{r}");

    let log = standin("Completed");
    let r = answer(&job(&work, "poll", ck));
    assert_eq!(r["outputs"]["result"], "out.tar", "{r}");
    let usd = r["facts"]["usd"].as_f64().unwrap();
    assert!((usd - 0.5).abs() < 0.01, "{r}");
    let log = log.borrow();
    assert!(log.iter().any(|q| q["save_to"] == "/work/out.tar"));
    let deleted = log.iter().filter(|q| q["method"] == "DELETE").count();
    assert_eq!(deleted, 3);
}

#[test]
fn a_failed_job_fails_with_its_cost() {
    let ck =
        json!({"job": "j", "started": fusion_compute_kit::job::now() - 360.0, "usd_per_hour": 1.0});
    let _log = standin("Failed");
    let r = answer(&job("/w", "poll", ck));
    assert!(r["error"].as_str().unwrap().contains("failed"), "{r}");
    assert!(r["facts"]["usd"].as_f64().unwrap() > 0.09);
}

#[test]
fn stop_cancels_and_deletes() {
    let log = standin("Running");
    let r = answer(&job("/w", "stop", json!({"job": "j"})));
    assert_eq!(r["outputs"]["stopped"], true, "{r}");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["url"].as_str().unwrap().contains("/jobs/j/cancel"))
    );
}

#[test]
fn missing_settings_say_where_to_set_them() {
    let mut j = job("/w", "start", Value::Null);
    j["settings"]["workspace"] = json!("");
    let r = answer(&j);
    assert!(
        r["error"].as_str().unwrap().contains("Settings › Plugins"),
        "{r}"
    );
}

/// A stand-in for `check`: sign-in, the workspace, its datastore, a container that keeps what's written, prices.
fn standin_for_check(signin_ok: bool, blob_ok: bool) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let kept: Rc<RefCell<Option<String>>> = Rc::default();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let path = u.split('?').next().unwrap_or("");
        match (m, path) {
            ("POST", "https://login.microsoftonline.com/t/oauth2/v2.0/token") if !signin_ok => {
                reply(
                    401,
                    json!({"error": "invalid_client", "error_description": "AADSTS7000215: Invalid client secret provided.\r\nTrace ID: x"}),
                )
            }
            ("POST", "https://login.microsoftonline.com/t/oauth2/v2.0/token") => {
                reply(200, json!({"token_type": "Bearer", "access_token": "tok"}))
            }
            ("GET", p) if p == WS => reply(200, json!({"name": "ws", "location": "eastus"})),
            ("GET", p) if p == format!("{WS}/datastores/workspaceblobstore") => reply(
                200,
                json!({"properties": {"accountName": "acct", "containerName": "azureml-blobstore-x",
                                      "endpoint": "core.windows.net", "datastoreType": "AzureBlob"}}),
            ),
            ("GET", "https://prices.azure.com/api/retail/prices") => reply(
                200,
                json!({"Items": [{"unitPrice": 0.526, "skuName": "NC4as T4 v3", "productName": "NCasT4_v3 Series"}]}),
            ),
            ("PUT", p) if p.ends_with("/fusion/check/check.txt") && !blob_ok => {
                reply(403, json!({"message": "AuthorizationPermissionMismatch"}))
            }
            ("PUT", p) if p.ends_with("/fusion/check/check.txt") => {
                *kept.borrow_mut() = req["body"].as_str().map(str::to_string);
                reply(201, json!({}))
            }
            ("GET", p) if p.ends_with("/fusion/check/check.txt") => match kept.borrow().clone() {
                Some(b) => json!({"status": 200, "headers": {}, "body": b}),
                None => reply(404, json!({})),
            },
            ("DELETE", _) => json!({"status": 202, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

fn check_job() -> Value {
    let mut j = job("/nowhere", "check", Value::Null);
    j["params"]["name"] = json!("check");
    j
}

#[test]
fn check_signs_in_finds_the_workspace_and_writes_to_the_datastore() {
    let log = standin_for_check(true, true);
    let r = answer(&check_job());
    let out = &r["outputs"];
    assert_eq!(out["ok"], json!(true), "{r}");
    let whats: Vec<&str> = out["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["what"].as_str().unwrap())
        .collect();
    assert_eq!(whats, ["Sign in", "Workspace", "Datastore", "Price"]);
    assert_eq!(out["usd_per_hour"], json!(0.526));
    let calls = log.borrow();
    // never a job or an environment
    assert!(!calls.iter().any(|c| c["method"] == "PUT"
        && (c["url"].as_str().unwrap().contains("/jobs/")
            || c["url"].as_str().unwrap().contains("/environments/"))));
    // the file is deleted after
    assert!(calls.iter().any(|c| {
        c["method"] == "DELETE"
            && c["url"]
                .as_str()
                .unwrap()
                .ends_with("/fusion/check/check.txt")
    }));
    // the secret never in a URL
    assert!(
        !calls
            .iter()
            .any(|c| c["url"].as_str().unwrap().contains("s3cret"))
    );
}

#[test]
fn check_says_which_part_failed() {
    let _log = standin_for_check(true, false);
    let r = answer(&check_job());
    let out = &r["outputs"];
    assert_eq!(out["ok"], json!(false), "{r}");
    let d = &out["checks"][2];
    assert_eq!(d["what"], json!("Datastore"));
    assert_eq!(d["ok"], json!(false));
    assert!(
        d["detail"]
            .as_str()
            .unwrap()
            .contains("Storage Blob Data Contributor"),
        "{r}"
    );

    let _log = standin_for_check(false, true);
    let r = answer(&check_job());
    let out = &r["outputs"];
    assert_eq!(out["checks"].as_array().unwrap().len(), 1, "{r}");
    assert!(
        out["checks"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("Invalid client secret"),
        "{r}"
    );
}
