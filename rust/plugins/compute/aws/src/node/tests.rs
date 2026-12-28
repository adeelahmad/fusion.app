//! The node against a stand-in S3 and SageMaker, on this computer.

use std::cell::RefCell;
use std::rc::Rc;

use fusion_compute_kit::net;
use serde_json::{Value, json};

use super::answer;

fn job(work: &str, action: &str, checkpoint: Value) -> Value {
    json!({
        "work": work,
        "params": {"action": action, "name": "speech-1", "bundle": "job.tar", "command": "sh remote.sh"},
        "settings": {"access_key_id": "AK", "secret_access_key": "SK", "session_token": "", "region": "eu-west-1",
                     "bucket": "my-bucket", "role_arn": "arn:aws:iam::1:role/sm", "instance_type": "ml.g5.xlarge",
                     "spot": false, "max_hours": 2, "s3_endpoint": "", "sagemaker_endpoint": "",
                     "image": "763104351884.dkr.ecr.{region}.amazonaws.com/pytorch-training:x"},
        "checkpoint": checkpoint,
    })
}

fn reply(status: u64, body: Value) -> Value {
    json!({"status": status, "headers": {}, "body": body.to_string()})
}

type Log = Rc<RefCell<Vec<Value>>>;

const SM: &str = "https://api.sagemaker.eu-west-1.amazonaws.com/";
const S3: &str = "https://my-bucket.s3.eu-west-1.amazonaws.com/";

fn standin(describe: Value) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let target = req["headers"]["x-amz-target"].as_str().unwrap_or("");
        match (m, u, target) {
            ("PUT", u, _) if u == format!("{S3}fusion/speech-1/input/job.tar") => {
                reply(200, json!({}))
            }
            ("POST", SM, "SageMaker.CreateTrainingJob") => {
                reply(200, json!({"TrainingJobArn": "arn:x"}))
            }
            ("POST", SM, "SageMaker.DescribeTrainingJob") => reply(200, describe.clone()),
            ("POST", SM, "SageMaker.StopTrainingJob") => reply(200, json!({})),
            ("GET", u, _) if u == format!("{S3}fusion/speech-1/live/progress.jsonl") => {
                json!({"status": 200, "headers": {}, "body": "{\"phase\":\"training\",\"step\":40}\n"})
            }
            ("GET", u, _) if u.starts_with(S3) => {
                json!({"status": 200, "headers": {}, "saved": 99})
            }
            ("DELETE", u, _) if u.starts_with(S3) => {
                json!({"status": 204, "headers": {}, "body": ""})
            }
            _ => reply(
                500,
                json!({"message": format!("unexpected {m} {u} {target}")}),
            ),
        }
    });
    log
}

fn work_with_job() -> String {
    let dir = std::env::temp_dir().join(format!("fusion-aws-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("job.tar"), vec![0u8; 4096]).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn start_uploads_and_creates_a_training_job() {
    let work = work_with_job();
    let log = standin(Value::Null);
    let r = answer(&job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    let name = r["checkpoint"]["job"].as_str().unwrap();
    assert!(
        name.starts_with("fusion-speech-1-") && name.len() <= 63,
        "{name}"
    );
    let log = log.borrow();
    assert_eq!(log[0]["body_file"], "/work/job.tar");
    let auth = log[0]["headers"]["authorization"].as_str().unwrap();
    assert!(auth.contains("/eu-west-1/s3/aws4_request"), "{auth}");
    let create = &log[1];
    let auth = create["headers"]["authorization"].as_str().unwrap();
    assert!(
        auth.contains("/eu-west-1/sagemaker/aws4_request") && auth.contains("x-amz-target"),
        "{auth}"
    );
    let body: Value = serde_json::from_str(create["body"].as_str().unwrap()).unwrap();
    let alg = &body["AlgorithmSpecification"];
    assert_eq!(
        alg["TrainingImage"],
        "763104351884.dkr.ecr.eu-west-1.amazonaws.com/pytorch-training:x"
    );
    assert!(
        alg["ContainerArguments"][0]
            .as_str()
            .unwrap()
            .contains("tar -xf /opt/ml/input/data/job/job.tar")
    );
    assert_eq!(
        body["InputDataConfig"][0]["DataSource"]["S3DataSource"]["S3Uri"],
        "s3://my-bucket/fusion/speech-1/input/"
    );
    assert_eq!(body["StoppingCondition"]["MaxRuntimeInSeconds"], 7200);
    assert_eq!(
        body["Environment"]["FUSION_RESULT"],
        "/opt/ml/model/out.tar"
    );
    assert_eq!(body["RoleArn"], "arn:aws:iam::1:role/sm");
}

#[test]
fn poll_waits_then_downloads_and_deletes_the_files() {
    let work = work_with_job();
    let ck = json!({"job": "fusion-speech-1-1", "started": 0.0});
    let _l = standin(
        json!({"TrainingJobStatus": "InProgress", "SecondaryStatus": "Training",
                            "SecondaryStatusTransitions": [{"StatusMessage": "Training image download completed."}]}),
    );
    let r = answer(&job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert!(
        r["checkpoint"]["message"]
            .as_str()
            .unwrap()
            .contains("Training")
    );
    assert_eq!(r["checkpoint"]["progress"][0]["step"], 40, "{r}");

    let log = standin(
        json!({"TrainingJobStatus": "Completed", "BillableTimeInSeconds": 600,
        "ModelArtifacts": {"S3ModelArtifacts": "s3://my-bucket/fusion/speech-1/output/fusion-speech-1-1/output/model.tar.gz"}}),
    );
    let r = answer(&job(&work, "poll", ck));
    assert_eq!(r["outputs"]["result"], "result.tar.gz", "{r}");
    let log = log.borrow();
    let get = log.iter().find(|q| q["method"] == "GET").unwrap();
    assert_eq!(get["save_to"], "/work/result.tar.gz");
    assert!(
        get["url"]
            .as_str()
            .unwrap()
            .ends_with("/output/model.tar.gz")
    );
    assert_eq!(log.iter().filter(|q| q["method"] == "DELETE").count(), 3);
}

#[test]
fn a_failed_job_says_why() {
    let _l = standin(
        json!({"TrainingJobStatus": "Failed", "FailureReason": "CapacityError: no ml.g5.xlarge"}),
    );
    let r = answer(&job("/w", "poll", json!({"job": "j"})));
    assert!(
        r["error"].as_str().unwrap().contains("CapacityError"),
        "{r}"
    );
}

#[test]
fn stop_stops_the_job_and_deletes_the_upload() {
    let log = standin(Value::Null);
    let r = answer(&job("/w", "stop", json!({"job": "j"})));
    assert_eq!(r["outputs"]["stopped"], true, "{r}");
    let log = log.borrow();
    assert_eq!(
        log[0]["headers"]["x-amz-target"],
        "SageMaker.StopTrainingJob"
    );
    assert_eq!(log[1]["method"], "DELETE");
}

#[test]
fn without_a_role_it_says_what_to_set() {
    let mut j = job("/w", "start", Value::Null);
    j["settings"]["role_arn"] = json!("");
    assert!(
        answer(&j)["error"]
            .as_str()
            .unwrap()
            .contains("execution role")
    );
}

#[test]
fn quote_gives_the_list_price_or_the_owners_own() {
    let r = answer(&job("/w", "quote", Value::Null));
    assert_eq!(r["outputs"]["usd_per_hour"], 1.408, "{r}");
    assert_eq!(r["outputs"]["estimated"], true);
    assert_eq!(r["outputs"]["max_hours"], 2.0);
    let mut j = job("/w", "quote", Value::Null);
    j["settings"]["usd_per_hour"] = json!(1.6);
    let r = answer(&j);
    assert_eq!(r["outputs"]["usd_per_hour"], 1.6, "{r}");
    assert_eq!(r["outputs"]["estimated"], false);
    let mut j = job("/w", "quote", Value::Null);
    j["settings"]["instance_type"] = json!("ml.x9.huge");
    let r = answer(&j);
    assert!(
        r["error"].as_str().unwrap().contains("Price per hour"),
        "{r}"
    );
}

#[test]
fn a_finished_job_reports_what_it_billed() {
    let work = work_with_job();
    let _log = standin(
        json!({"TrainingJobStatus": "Completed", "BillableTimeInSeconds": 1800,
        "ModelArtifacts": {"S3ModelArtifacts": "s3://my-bucket/fusion/speech-1/output/j/output/model.tar.gz"}}),
    );
    let r = answer(&job(
        &work,
        "poll",
        json!({"job": "j", "started": 1.0, "usd_per_hour": 1.408}),
    ));
    assert_eq!(r["outputs"]["result"], "result.tar.gz", "{r}");
    let usd = r["facts"]["usd"].as_f64().unwrap();
    assert!((usd - 0.704).abs() < 1e-9, "{r}");
    let _log = standin(
        json!({"TrainingJobStatus": "Failed", "BillableTimeInSeconds": 360, "FailureReason": "OOM"}),
    );
    let r = answer(&job(
        &work,
        "poll",
        json!({"job": "j", "started": 1.0, "usd_per_hour": 1.0}),
    ));
    assert!(r["error"].as_str().unwrap().contains("OOM"), "{r}");
    assert!(
        (r["facts"]["usd"].as_f64().unwrap() - 0.1).abs() < 1e-9,
        "{r}"
    );
}

fn text(status: u64, body: &str) -> Value {
    json!({"status": status, "headers": {}, "body": body})
}

/// A stand-in for a check: STS, a bucket that keeps what's written, SageMaker's job list and IAM's role.
fn standin_for_check(role_trust: &'static str, limit: bool) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let kept: Rc<RefCell<Option<String>>> = Rc::default();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let target = req["headers"]["x-amz-target"].as_str().unwrap_or("");
        match (m, u) {
            ("POST", "https://sts.eu-west-1.amazonaws.com/") => text(
                200,
                "<GetCallerIdentityResponse><GetCallerIdentityResult><Arn>arn:aws:iam::1:user/fusion</Arn>\
                 <Account>1</Account></GetCallerIdentityResult></GetCallerIdentityResponse>",
            ),
            ("POST", "https://iam.amazonaws.com/") => text(
                200,
                &format!(
                    "<GetRoleResponse><AssumeRolePolicyDocument>{role_trust}</AssumeRolePolicyDocument></GetRoleResponse>"
                ),
            ),
            ("POST", SM) if target == "SageMaker.ListTrainingJobs" => {
                reply(200, json!({"TrainingJobSummaries": []}))
            }
            ("POST", SM) if target == "SageMaker.CreateTrainingJob" && limit => reply(
                400,
                json!({"__type": "ResourceLimitExceeded", "message": "The account-level service limit 'ml.g5.xlarge for training job usage' is 0 Instances"}),
            ),
            ("PUT", u) if u.starts_with(S3) => {
                *kept.borrow_mut() = req["body"].as_str().map(str::to_string);
                reply(200, json!({}))
            }
            ("GET", u) if u.starts_with(S3) => kept
                .borrow()
                .clone()
                .map_or_else(|| reply(404, json!({})), |b| text(200, &b)),
            ("DELETE", _) => text(204, ""),
            _ => reply(
                500,
                json!({"message": format!("unexpected {m} {u} {target}")}),
            ),
        }
    });
    log
}

#[test]
fn check_tries_the_keys_the_bucket_sagemaker_and_the_role() {
    let log = standin_for_check("%7B%22Service%22%3A%22sagemaker.amazonaws.com%22%7D", false);
    let r = answer(&job("/w", "check", Value::Null));
    let out = &r["outputs"];
    assert_eq!(out["ok"], true, "{r}");
    let what: Vec<&str> = out["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["what"].as_str().unwrap())
        .collect();
    assert_eq!(
        what,
        [
            "Access key",
            "S3 bucket",
            "SageMaker",
            "Execution role",
            "Price"
        ]
    );
    assert!(
        out["checks"][0]["detail"]
            .as_str()
            .unwrap()
            .contains("arn:aws:iam::1:user/fusion")
    );
    let log = log.borrow();
    // nothing started, and the check's file deleted
    assert!(
        !log.iter()
            .any(|q| q["headers"]["x-amz-target"] == "SageMaker.CreateTrainingJob")
    );
    assert!(
        log.iter().any(
            |q| q["method"] == "DELETE" && q["url"] == format!("{S3}fusion/speech-1/check.txt")
        )
    );
    // IAM is signed for us-east-1, STS for the region
    let iam = log
        .iter()
        .find(|q| q["url"] == "https://iam.amazonaws.com/")
        .unwrap();
    assert!(
        iam["headers"]["authorization"]
            .as_str()
            .unwrap()
            .contains("/us-east-1/iam/aws4_request")
    );
    assert!(iam["body"].as_str().unwrap().contains("RoleName=sm"));
}

#[test]
fn check_finds_a_role_sagemaker_may_not_use() {
    let _log = standin_for_check("%7B%22Service%22%3A%22ec2.amazonaws.com%22%7D", false);
    let r = answer(&job("/w", "check", Value::Null));
    assert_eq!(r["outputs"]["ok"], false, "{r}");
    let role = r["outputs"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["what"] == "Execution role")
        .unwrap()
        .clone();
    assert!(
        role["detail"].as_str().unwrap().contains("trust policy"),
        "{role}"
    );
}

#[test]
fn no_quota_for_the_instance_says_how_to_ask_for_one() {
    let work = std::env::temp_dir().join(format!("fusion-aws-quota-{}", std::process::id()));
    std::fs::create_dir_all(&work).unwrap();
    std::fs::write(work.join("job.tar"), vec![0u8; 64]).unwrap();
    let _log = standin_for_check("", true);
    let r = answer(&job(&work.to_string_lossy(), "start", Value::Null));
    let e = r["error"].as_str().unwrap();
    assert!(
        e.contains("Service Quotas") && e.contains("ml.g5.xlarge for training job usage"),
        "{e}"
    );
}

#[test]
fn a_trial_may_ask_for_another_instance_and_fewer_hours() {
    let mut j = job("/w", "quote", Value::Null);
    j["params"]["instance_type"] = json!("ml.g4dn.xlarge");
    j["params"]["max_hours"] = json!(0.25);
    j["settings"]["usd_per_hour"] = json!(2.0); // the owner's price is for ml.g5.xlarge
    let q = &answer(&j)["outputs"];
    assert_eq!(q["max_hours"], 0.25);
    assert_eq!(q["usd_per_hour"], 0.736);
    assert_eq!(q["estimated"], true);
    assert!(q["what"].as_str().unwrap().contains("ml.g4dn.xlarge"));
}
