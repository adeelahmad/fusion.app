//! The node against a stand-in RunPod (its API and its S3 store), on this computer.

use std::cell::RefCell;
use std::rc::Rc;

use fusion_compute_kit::net;
use serde_json::{Value, json};

use super::answer;

fn job(work: &str, action: &str, checkpoint: Value) -> Value {
    json!({
        "work": work,
        "params": {"action": action, "name": "speech-1", "bundle": "job.tar", "command": "sh remote.sh"},
        "settings": {"api_key": "rk", "s3_access_key": "ak", "s3_secret_key": "sk", "data_center": "EU-RO-1",
                     "gpu": "NVIDIA GeForce RTX 4090", "image": "img", "max_hours": 2, "api": "", "s3": ""},
        "checkpoint": checkpoint,
    })
}

fn reply(status: u64, body: Value) -> Value {
    json!({"status": status, "headers": {}, "body": body.to_string()})
}

type Log = Rc<RefCell<Vec<Value>>>;

/// A stand-in that answers by method and URL, and logs every call.
fn standin(result_ready: bool, pod_status: &'static str) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        match (m, u) {
            ("POST", "https://api.runpod.io/v2/network-volumes") => {
                reply(201, json!({"id": "vol1"}))
            }
            ("PUT", u) if u.ends_with("/vol1/fusion-speech-1/job.tar") => reply(200, json!({})),
            ("POST", "https://api.runpod.io/v2/pods") => reply(
                201,
                json!({"id": "pod1", "status": "PROVISIONING", "cost": 0.59}),
            ),
            ("GET", "https://api.runpod.io/v2/catalog/gpus/NVIDIA%20GeForce%20RTX%204090") => {
                reply(
                    200,
                    json!({"id": "NVIDIA GeForce RTX 4090", "price": {"secure": 0.69, "community": 0.34}}),
                )
            }
            ("GET", u) if u.ends_with("/vol1/fusion-speech-1/progress.jsonl") => {
                json!({"status": 200, "headers": {}, "body": "{\"phase\":\"training\",\"step\":40,\"of\":200,\"loss\":1.5}\n"})
            }
            ("GET", u) if u.ends_with("/out.tar") => {
                if result_ready {
                    json!({"status": 200, "headers": {}, "saved": 1234})
                } else {
                    reply(404, json!({}))
                }
            }
            ("GET", "https://api.runpod.io/v2/pods/pod1") => reply(
                200,
                json!({"id": "pod1", "status": pod_status, "cost": 0.6}),
            ),
            ("DELETE", _) => json!({"status": 204, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

fn work_with_job() -> String {
    let dir = std::env::temp_dir().join(format!("fusion-runpod-test-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(dir.join("job.tar"), vec![0u8; 2048]).unwrap();
    dir.to_string_lossy().into_owned()
}

#[test]
fn start_makes_a_volume_uploads_and_starts_a_pod() {
    let work = work_with_job();
    let log = standin(false, "RUNNING");
    let r = answer(&job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    let ck = &r["checkpoint"];
    assert_eq!(ck["volume"], "vol1");
    assert_eq!(ck["pod"], "pod1");
    assert!(ck["started"].as_f64().unwrap() > 0.0);
    // the pod's own rate, and its volume's storage
    let rate = ck["usd_per_hour"].as_f64().unwrap();
    assert!(rate > 0.59 && rate < 0.65, "{rate}");
    let log = log.borrow();
    assert_eq!(log.len(), 4);
    let vol: Value = serde_json::from_str(log[0]["body"].as_str().unwrap()).unwrap();
    assert_eq!(vol["dataCenter"], "EU-RO-1");
    assert!(vol["size"].as_u64().unwrap() >= 10);
    assert_eq!(log[0]["headers"]["authorization"], "Bearer rk");
    // the job goes up as a file the host streams, signed for RunPod's store in the data center
    let put = &log[2];
    assert_eq!(
        put["url"],
        "https://s3api-eu-ro-1.runpod.io/vol1/fusion-speech-1/job.tar"
    );
    assert_eq!(put["body_file"], "/work/job.tar");
    let auth = put["headers"]["authorization"].as_str().unwrap();
    assert!(
        auth.contains("Credential=ak/") && auth.contains("/EU-RO-1/s3/aws4_request"),
        "{auth}"
    );
    assert_eq!(put["headers"]["x-amz-content-sha256"], "UNSIGNED-PAYLOAD");
    let pod: Value = serde_json::from_str(log[3]["body"].as_str().unwrap()).unwrap();
    assert_eq!(pod["gpu"]["id"], "NVIDIA GeForce RTX 4090");
    assert_eq!(pod["mounts"]["network"][0]["volumeId"], "vol1");
    let cmd = pod["cmd"][0].as_str().unwrap();
    assert!(
        cmd.contains("FUSION_RESULT=/runpod-volume/fusion-speech-1/out.tar"),
        "{cmd}"
    );
    assert!(
        cmd.contains("FUSION_MAX_SECONDS=7200 sh remote.sh"),
        "{cmd}"
    );
}

#[test]
fn poll_waits_then_brings_the_result_back_and_cleans_up() {
    let work = work_with_job();
    let ck = json!({"volume": "vol1", "pod": "pod1", "run": "fusion-speech-1", "max_s": 7200, "volume_gb": 20,
                    "started": fusion_compute_kit::job::now() - 1800.0, "usd_per_hour": 0.5});
    let _log = standin(false, "RUNNING");
    let r = answer(&job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert!(
        r["checkpoint"]["message"]
            .as_str()
            .unwrap()
            .contains("training")
    );
    assert_eq!(r["checkpoint"]["progress"][0]["step"], 40, "{r}");
    // the rate follows the pod's own
    let rate = r["checkpoint"]["usd_per_hour"].as_f64().unwrap();
    assert!(rate > 0.6 && rate < 0.61, "{rate}");

    let log = standin(true, "RUNNING");
    let r = answer(&job(&work, "poll", ck));
    assert_eq!(r["outputs"]["result"], "out.tar", "{r}");
    // half an hour at $0.50 an hour
    let usd = r["facts"]["usd"].as_f64().unwrap();
    assert!((usd - 0.25).abs() < 0.01, "{r}");
    let log = log.borrow();
    assert_eq!(log[0]["save_to"], "/work/out.tar");
    let deleted: Vec<&str> = log
        .iter()
        .filter(|q| q["method"] == "DELETE")
        .map(|q| q["url"].as_str().unwrap())
        .collect();
    assert!(
        deleted.contains(&"https://api.runpod.io/v2/pods/pod1"),
        "{deleted:?}"
    );
    assert!(
        deleted.contains(&"https://api.runpod.io/v2/network-volumes/vol1"),
        "{deleted:?}"
    );
}

#[test]
fn a_pod_that_ended_without_a_result_fails_and_is_removed() {
    let work = work_with_job();
    let ck = json!({"volume": "vol1", "pod": "pod1", "started": fusion_compute_kit::job::now(), "max_s": 7200});
    let log = standin(false, "EXITED");
    let r = answer(&job(&work, "poll", ck));
    assert!(r["error"].as_str().unwrap().contains("exited"), "{r}");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["method"] == "DELETE" && q["url"].as_str().unwrap().ends_with("/pods/pod1"))
    );
}

#[test]
fn past_its_hours_it_is_stopped() {
    let work = work_with_job();
    let ck = json!({"volume": "vol1", "pod": "pod1", "started": 0.0, "max_s": 7200});
    let _log = standin(false, "RUNNING");
    let r = answer(&job(&work, "poll", ck));
    assert!(
        r["error"].as_str().unwrap().contains("no result after"),
        "{r}"
    );
}

#[test]
fn missing_keys_say_where_to_set_them() {
    let mut j = job("/w", "start", Value::Null);
    j["settings"]["api_key"] = json!("");
    let r = answer(&j);
    assert!(
        r["error"].as_str().unwrap().contains("Settings › Plugins"),
        "{r}"
    );
}

#[test]
fn stop_removes_the_pod_and_the_volume() {
    let log = standin(false, "RUNNING");
    let r = answer(&job("/w", "stop", json!({"volume": "vol1", "pod": "pod1"})));
    assert_eq!(r["outputs"]["stopped"], true, "{r}");
    assert_eq!(
        log.borrow()
            .iter()
            .filter(|q| q["method"] == "DELETE")
            .count(),
        5
    );
}

#[test]
fn quote_gives_the_hourly_price_before_a_run() {
    let log = standin(false, "RUNNING");
    let r = answer(&job("/w", "quote", Value::Null));
    let q = &r["outputs"];
    let rate = q["usd_per_hour"].as_f64().unwrap();
    assert!(rate > 0.69 && rate < 0.70, "{r}");
    assert_eq!(q["max_hours"], 2.0);
    assert_eq!(q["estimated"], false);
    assert!(q["what"].as_str().unwrap().contains("RTX 4090"), "{r}");
    assert_eq!(log.borrow().len(), 1, "a quote makes nothing");
    let mut j = job("/w", "quote", Value::Null);
    j["settings"]["cloud"] = json!("COMMUNITY");
    let r = answer(&j);
    assert!(r["outputs"]["usd_per_hour"].as_f64().unwrap() < 0.35, "{r}");
    j["settings"]["gpu"] = json!("No Such GPU");
    let r = answer(&j);
    assert!(r["error"].as_str().unwrap().contains("price"), "{r}");
}

/// RunPod's catalog with stock: a cheap card with none in EU-RO-1, a 6 GB one (too small), and two with stock.
fn catalog() -> Value {
    let dc = |a: &str| json!([{"id": "EU-RO-1", "name": "EU RO 1", "availability": a}]);
    json!({"gpus": [
        {"id": "NVIDIA RTX 2000 Ada", "memory": 16, "price": {"secure": 0.24, "community": 0.12}, "dataCenters": dc("NONE")},
        {"id": "NVIDIA GeForce RTX 3060", "memory": 6, "price": {"secure": 0.10, "community": 0.05}, "dataCenters": dc("HIGH")},
        {"id": "NVIDIA RTX A4000", "memory": 16, "price": {"secure": 0.25, "community": 0.17}, "dataCenters": dc("MEDIUM")},
        {"id": "NVIDIA GeForce RTX 4090", "memory": 24, "price": {"secure": 0.69, "community": 0.34}, "dataCenters": dc("LOW")},
    ]})
}

/// A stand-in with the catalog, a volume for a check, and a store that keeps what's written.
fn standin_with_catalog(s3_ok: bool) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let kept: Rc<RefCell<Option<String>>> = Rc::default();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        match m {
            "GET" if u.starts_with("https://api.runpod.io/v2/catalog/gpus?") => {
                reply(200, catalog())
            }
            "GET" if u.starts_with("https://api.runpod.io/v2/catalog/gpus/") => {
                let id = u.rsplit('/').next().unwrap().replace("%20", " ");
                let g = catalog()["gpus"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .find(|g| g["id"] == id.as_str())
                    .cloned();
                g.map_or_else(
                    || reply(404, json!({"detail": "no such GPU"})),
                    |g| reply(200, g),
                )
            }
            "POST" if u.ends_with("/v2/network-volumes") => reply(201, json!({"id": "vol9"})),
            "POST" if u.ends_with("/v2/pods") => reply(201, json!({"id": "pod9", "cost": 0.17})),
            "PUT" if !s3_ok => reply(403, json!({"message": "SignatureDoesNotMatch"})),
            "PUT" => {
                *kept.borrow_mut() = req["body"].as_str().map(str::to_string);
                reply(200, json!({}))
            }
            "GET" if u.contains("s3api-") => match kept.borrow().clone() {
                Some(b) => json!({"status": 200, "headers": {}, "body": b}),
                None => reply(404, json!({})),
            },
            "DELETE" => json!({"status": 204, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

#[test]
fn check_tries_the_keys_and_the_gpu_and_removes_its_volume() {
    let log = standin_with_catalog(true);
    let r = answer(&job("/w", "check", Value::Null));
    let out = &r["outputs"];
    assert_eq!(out["ok"], true, "{r}");
    let what: Vec<&str> = out["checks"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["what"].as_str().unwrap())
        .collect();
    assert_eq!(what, ["API key", "GPU", "Network volume", "S3 keys"]);
    assert_eq!(out["gpu"], "NVIDIA GeForce RTX 4090");
    assert_eq!(out["cheapest"]["gpu"], "NVIDIA RTX A4000");
    let log = log.borrow();
    // the catalog asked for one GPU per pod, the trainer's CUDA, and the secure cloud (the default)
    let cat = log[0]["url"].as_str().unwrap();
    assert!(
        cat.contains("include=AVAILABILITY")
            && cat.contains("minCudaVersion=13.0")
            && cat.contains("cloud=SECURE"),
        "{cat}"
    );
    // no pod; the check's volume made at the least size and removed
    assert!(
        !log.iter()
            .any(|q| q["url"].as_str().unwrap().ends_with("/pods"))
    );
    let vol: Value = serde_json::from_str(
        log.iter().find(|q| q["method"] == "POST").unwrap()["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(vol["size"], 10);
    assert!(
        log.iter().any(|q| q["method"] == "DELETE"
            && q["url"] == "https://api.runpod.io/v2/network-volumes/vol9")
    );
}

#[test]
fn check_says_which_part_failed() {
    let _log = standin_with_catalog(false);
    let r = answer(&job("/w", "check", Value::Null));
    let out = &r["outputs"];
    assert_eq!(out["ok"], false, "{r}");
    let s3 = out["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["what"] == "S3 keys")
        .unwrap();
    assert_eq!(s3["ok"], false);
    assert!(
        s3["detail"].as_str().unwrap().contains("S3 API Keys"),
        "{s3}"
    );

    // a GPU with no stock there
    let _log = standin_with_catalog(true);
    let mut j = job("/w", "check", Value::Null);
    j["params"]["gpu"] = json!("NVIDIA RTX 2000 Ada");
    let r = answer(&j);
    let gpu = r["outputs"]["checks"]
        .as_array()
        .unwrap()
        .iter()
        .find(|s| s["what"] == "GPU")
        .unwrap()
        .clone();
    assert_eq!(gpu["ok"], false);
    assert!(
        gpu["detail"]
            .as_str()
            .unwrap()
            .contains("no NVIDIA RTX 2000 Ada free"),
        "{gpu}"
    );
}

#[test]
fn a_trial_takes_the_cheapest_gpu_with_stock_and_its_own_hours() {
    let work = work_with_job();
    let log = standin_with_catalog(true);
    let mut j = job(&work, "start", Value::Null);
    j["params"]["gpu"] = json!("cheapest");
    j["params"]["cloud"] = json!("COMMUNITY");
    j["params"]["max_hours"] = json!(1.0 / 3.0);
    let r = answer(&j);
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["max_s"], 1200);
    let log = log.borrow();
    let pod: Value = serde_json::from_str(
        log.iter()
            .find(|q| q["url"].as_str().unwrap().ends_with("/v2/pods"))
            .unwrap()["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    // a 6 GB card is too small, a card with no stock there is skipped
    assert_eq!(pod["gpu"]["id"], "NVIDIA RTX A4000");
    assert_eq!(pod["gpu"]["minCudaVersion"], "13.0");
    assert_eq!(pod["cloud"], "COMMUNITY");
    assert!(
        pod["cmd"][0]
            .as_str()
            .unwrap()
            .contains("FUSION_MAX_SECONDS=1200 ")
    );
}

#[test]
fn a_call_never_runs_longer_than_the_settings_allow() {
    let mut j = job("/w", "quote", Value::Null);
    j["params"]["max_hours"] = json!(10);
    assert_eq!(fusion_compute_kit::job::max_seconds(&j), 7200);
    j["params"]["max_hours"] = json!(0.0001);
    assert_eq!(fusion_compute_kit::job::max_seconds(&j), 300);
}

/// The stand-in, plus RunPod's GraphQL: the lowest spot bid, and spot pods `spot1`, `spot2`, … (none when
/// `no_spot`).
fn standin_spot(pod_status: &'static str, no_spot: bool) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let n = Rc::new(RefCell::new(0));
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        let body: Value =
            serde_json::from_str(req["body"].as_str().unwrap_or("null")).unwrap_or(Value::Null);
        let q = body["query"].as_str().unwrap_or("");
        match (m, u) {
            ("POST", "https://api.runpod.io/graphql") if q.contains("minimumBidPrice") => reply(
                200,
                json!({"data": {"gpuTypes": [{"id": "x", "lowestPrice": {"minimumBidPrice": 0.21, "uninterruptablePrice": 0.69}}]}}),
            ),
            ("POST", "https://api.runpod.io/graphql") if q.contains("podRentInterruptable") => {
                if no_spot {
                    return reply(
                        200,
                        json!({"errors": [{"message": "There are no longer any instances available"}]}),
                    );
                }
                *n.borrow_mut() += 1;
                reply(
                    200,
                    json!({"data": {"podRentInterruptable": {"id": format!("spot{}", n.borrow()), "costPerHr": 0.22, "desiredStatus": "RUNNING"}}}),
                )
            }
            ("POST", "https://api.runpod.io/v2/network-volumes") => {
                reply(201, json!({"id": "vol1"}))
            }
            ("PUT", u) if u.ends_with("/vol1/fusion-speech-1/job.tar") => reply(200, json!({})),
            ("GET", u) if u.ends_with("/out.tar") => reply(404, json!({})),
            ("GET", u) if u.starts_with("https://api.runpod.io/v2/pods/") => {
                reply(200, json!({"id": "x", "status": pod_status, "cost": 0.22}))
            }
            ("GET", u) if u.starts_with("https://api.runpod.io/v2/catalog/gpus/") => reply(
                200,
                json!({"id": "NVIDIA GeForce RTX 4090", "price": {"secure": 0.69, "community": 0.34}}),
            ),
            ("DELETE", _) => json!({"status": 204, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

fn spot_job(work: &str, action: &str, checkpoint: Value) -> Value {
    let mut j = job(work, action, checkpoint);
    j["settings"]["spot"] = json!(true);
    j
}

#[test]
fn spot_quotes_the_lowest_bid_and_starts_an_interruptible_pod_on_the_volume() {
    let work = work_with_job();
    let _log = standin_spot("RUNNING", false);
    let q = answer(&spot_job(&work, "quote", Value::Null));
    let usd = q["outputs"]["usd_per_hour"].as_f64().unwrap();
    assert!(usd > 0.21 && usd < 0.23, "{q}");
    assert_eq!(q["outputs"]["estimated"], true);
    assert!(q["outputs"]["what"].as_str().unwrap().contains("spot"));

    let log = standin_spot("RUNNING", false);
    let r = answer(&spot_job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    let ck = &r["checkpoint"];
    assert_eq!(ck["pod"], "spot1");
    assert_eq!(ck["spot"]["bid"], 0.21);
    let log = log.borrow();
    let rent = log
        .iter()
        .find(|q| {
            q["body"]
                .as_str()
                .unwrap_or("")
                .contains("podRentInterruptable")
        })
        .unwrap();
    // the key goes in a header, never in the address
    assert_eq!(rent["headers"]["authorization"], "Bearer rk");
    assert!(!rent["url"].as_str().unwrap().contains("rk"));
    let body: Value = serde_json::from_str(rent["body"].as_str().unwrap()).unwrap();
    let input = &body["variables"]["input"];
    assert_eq!(input["networkVolumeId"], "vol1");
    assert_eq!(input["dataCenterId"], "EU-RO-1");
    assert_eq!(input["bidPerGpu"], 0.21);
    let args = input["dockerArgs"].as_str().unwrap();
    assert!(args.starts_with("bash -c '"), "{args}");
    assert!(
        args.contains("FUSION_CHECKPOINT_DIR=/runpod-volume/fusion-speech-1/ck"),
        "{args}"
    );
}

#[test]
fn a_spot_pod_taken_back_is_replaced_on_the_same_volume_until_the_limit() {
    let work = work_with_job();
    let ck = json!({"volume": "vol1", "pod": "spot1", "run": "fusion-speech-1", "max_s": 7200, "volume_gb": 20,
                    "started": fusion_compute_kit::job::now(), "usd_per_hour": 0.3,
                    "spot": {"gpu": "NVIDIA GeForce RTX 4090", "bid": 0.21, "interruptions": 0}});
    let log = standin_spot("EXITED", false);
    let r = answer(&spot_job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["pod"], "spot1");
    assert_eq!(r["checkpoint"]["spot"]["interruptions"], 1);
    assert!(
        r["checkpoint"]["message"]
            .as_str()
            .unwrap()
            .contains("resumes from the last checkpoint")
    );
    // the old pod removed, the volume kept
    let deleted: Vec<String> = log
        .borrow()
        .iter()
        .filter(|q| q["method"] == "DELETE")
        .map(|q| q["url"].as_str().unwrap().to_string())
        .collect();
    assert_eq!(deleted, ["https://api.runpod.io/v2/pods/spot1"]);

    // none free at the bid: it waits, keeping the volume, and tries again
    let _log = standin_spot("EXITED", true);
    let r = answer(&spot_job(&work, "poll", ck.clone()));
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["pod"], "");
    let again = r["checkpoint"].clone();
    let _log = standin_spot("EXITED", false);
    let r = answer(&spot_job(&work, "poll", again));
    assert_eq!(r["checkpoint"]["pod"], "spot1");
    // that retry isn't counted as another interruption
    assert_eq!(r["checkpoint"]["spot"]["interruptions"], 1);

    // taken back too often: it gives up and cleans up
    let mut worn = ck;
    worn["spot"]["interruptions"] = json!(super::MAX_INTERRUPTIONS);
    let log = standin_spot("EXITED", false);
    let r = answer(&spot_job(&work, "poll", worn));
    assert!(r["error"].as_str().unwrap().contains("taken back"), "{r}");
    assert!(log.borrow().iter().any(|q| {
        q["method"] == "DELETE"
            && q["url"]
                .as_str()
                .unwrap()
                .ends_with("/network-volumes/vol1")
    }));
}

// Proxy mode: only the API key, the job and the result through the pod's HTTPS proxy.

const PROXY: &str = "https://pod7-8000.proxy.runpod.net";

fn proxy_job(work: &str, action: &str, checkpoint: Value) -> Value {
    let mut j = job(work, action, checkpoint);
    j["settings"]["s3_access_key"] = json!("");
    j["settings"]["s3_secret_key"] = json!("");
    j
}

/// A work folder of its own holding a (sparse) job of `size` bytes.
fn work_sized(name: &str, size: u64) -> String {
    let dir = std::env::temp_dir().join(format!("fusion-runpod-{name}-{}", std::process::id()));
    std::fs::create_dir_all(&dir).unwrap();
    let f = std::fs::File::create(dir.join("job.tar")).unwrap();
    f.set_len(size).unwrap();
    dir.to_string_lossy().into_owned()
}

/// A stand-in RunPod with a pod whose server is in `state` (`down`: not answering yet); `GET /out` writes the
/// asked range into the work folder as the host would.
fn proxy_standin(work: &str, state: &'static str, out_size: u64) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    let work = work.to_string();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        let (m, u) = (
            req["method"].as_str().unwrap_or(""),
            req["url"].as_str().unwrap_or(""),
        );
        if let Some(path) = u.strip_prefix(PROXY) {
            if req["headers"]["x-fusion-token"] != "t0k" {
                return reply(403, json!({"error": "wrong token"}));
            }
            return match (m, path) {
                ("GET", "/status") if state == "down" => reply(502, json!({})),
                ("GET", "/status") => reply(
                    200,
                    json!({"state": state, "out_size": out_size, "log": "line 1\nTraceback: boom"}),
                ),
                ("PUT", p) if p.starts_with("/job?offset=") => reply(200, json!({})),
                ("POST", p) if p.starts_with("/start?size=") => reply(200, json!({})),
                ("GET", "/out") => {
                    let range = req["headers"]["range"].as_str().unwrap();
                    let (a, b) = range.trim_start_matches("bytes=").split_once('-').unwrap();
                    let (a, b): (u64, u64) = (a.parse().unwrap(), b.parse().unwrap());
                    let name = req["save_to"]
                        .as_str()
                        .unwrap()
                        .trim_start_matches("/work/");
                    std::fs::write(format!("{work}/{name}"), vec![7u8; (b - a + 1) as usize])
                        .unwrap();
                    json!({"status": 206, "headers": {}, "saved": b - a + 1})
                }
                _ => reply(404, json!({})),
            };
        }
        match (m, u) {
            ("POST", "https://api.runpod.io/v2/pods") => {
                reply(201, json!({"id": "pod7", "cost": 0.59}))
            }
            ("GET", "https://api.runpod.io/v2/catalog/gpus/NVIDIA%20GeForce%20RTX%204090") => {
                reply(
                    200,
                    json!({"id": "NVIDIA GeForce RTX 4090", "price": {"secure": 0.69}}),
                )
            }
            ("GET", "https://api.runpod.io/v2/pods/pod7") => {
                reply(200, json!({"id": "pod7", "status": "RUNNING", "cost": 0.6}))
            }
            ("DELETE", _) => json!({"status": 204, "headers": {}, "body": ""}),
            _ => reply(500, json!({"message": format!("unexpected {m} {u}")})),
        }
    });
    log
}

fn proxy_ck(phase: &str, size: u64) -> Value {
    json!({"mode": "proxy", "phase": phase, "pod": "pod7", "token": "t0k", "run": "fusion-speech-1",
           "bundle": "job.tar", "size": size, "uploaded": 0, "errors": 0, "max_s": 7200,
           "started": fusion_compute_kit::job::now() - 1800.0, "usd_per_hour": 0.5})
}

#[test]
fn without_s3_keys_the_pod_serves_the_job_through_its_proxy() {
    let work = work_sized("proxy-start", 2048);
    let log = proxy_standin(&work, "down", 0);
    let r = answer(&proxy_job(&work, "start", Value::Null));
    assert_eq!(r["pending"], true, "{r}");
    let ck = &r["checkpoint"];
    assert_eq!(ck["mode"], "proxy");
    assert_eq!(ck["phase"], "booting");
    assert_eq!(ck["pod"], "pod7");
    assert!(ck.get("volume").is_none(), "{ck}");
    let token = ck["token"].as_str().unwrap();
    assert_eq!(token.len(), 64, "{token}");
    // the pod's rate alone: no volume
    assert_eq!(ck["usd_per_hour"], 0.59);
    let log = log.borrow();
    assert!(
        !log.iter()
            .any(|q| q["url"].as_str().unwrap().contains("network-volumes")),
        "no volume in proxy mode"
    );
    let pod: Value = serde_json::from_str(
        log.iter()
            .find(|q| q["url"] == "https://api.runpod.io/v2/pods")
            .unwrap()["body"]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(pod["ports"], json!(["8000/http"]));
    assert!(pod.get("mounts").is_none(), "{pod}");
    assert_eq!(pod["env"]["FUSION_TOKEN"], token);
    assert_eq!(pod["env"]["FUSION_COMMAND"], "sh remote.sh");
    assert_eq!(pod["env"]["FUSION_MAX_SECONDS"], "7200");
    assert!(pod["disk"].as_u64().unwrap() >= 60);
    let cmd = pod["cmd"][0].as_str().unwrap();
    assert!(
        cmd.contains("ThreadingHTTPServer") && cmd.ends_with("exec python3 /serve.py\n"),
        "{cmd}"
    );
    // a second run has another token
    drop(log);
    let again = answer(&proxy_job(&work, "start", Value::Null));
    assert_ne!(again["checkpoint"]["token"].as_str().unwrap(), token);
}

#[test]
fn s3_mode_is_kept_when_both_keys_are_set() {
    let work = work_sized("proxy-s3", 2048);
    let _log = standin(false, "RUNNING");
    let r = answer(&job(&work, "start", Value::Null));
    assert_eq!(r["checkpoint"]["volume"], "vol1", "{r}");
    assert!(r["checkpoint"].get("mode").is_none());
    // one key alone is a mistake, said so
    let mut j = job(&work, "start", Value::Null);
    j["settings"]["s3_secret_key"] = json!("");
    let e = answer(&j)["error"].as_str().unwrap().to_string();
    assert!(e.contains("Only one of the RunPod S3 keys"), "{e}");
}

#[test]
fn a_booting_pod_is_waited_for() {
    let work = work_sized("proxy-boot", 2048);
    let log = proxy_standin(&work, "down", 0);
    let r = answer(&proxy_job(&work, "poll", proxy_ck("booting", 2048)));
    assert_eq!(r["pending"], true, "{r}");
    assert_eq!(r["checkpoint"]["phase"], "booting");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["url"] == "https://api.runpod.io/v2/pods/pod7")
    );
}

#[test]
fn once_up_the_job_goes_in_parts_then_starts() {
    let part = super::proxy::PART;
    let size = part * 2 + 5;
    let work = work_sized("proxy-upload", size);
    let log = proxy_standin(&work, "waiting", 0);
    let r = answer(&proxy_job(&work, "poll", proxy_ck("booting", size)));
    assert_eq!(r["checkpoint"]["phase"], "training", "{r}");
    assert_eq!(r["checkpoint"]["uploaded"], size);
    let log = log.borrow();
    let puts: Vec<&Value> = log.iter().filter(|q| q["method"] == "PUT").collect();
    assert_eq!(puts.len(), 3);
    for (i, (off, len)) in [(0, part), (part, part), (part * 2, 5)].iter().enumerate() {
        assert_eq!(
            puts[i]["url"],
            format!("{PROXY}/job?offset={off}"),
            "{:?}",
            puts[i]
        );
        assert_eq!(puts[i]["body_file"], "/work/job.tar");
        assert_eq!(puts[i]["body_range"], json!([off, len]));
    }
    let start = log.last().unwrap();
    assert_eq!(start["method"], "POST");
    assert_eq!(start["url"], format!("{PROXY}/start?size={size}"));
    // every call to the pod carries the run's token
    assert!(
        log.iter()
            .filter(|q| q["url"].as_str().unwrap().starts_with(PROXY))
            .all(|q| q["headers"]["x-fusion-token"] == "t0k")
    );
}

#[test]
fn a_done_pod_gives_its_result_in_ranges_joined_then_is_removed() {
    let part = super::proxy::PART;
    let out = part + 10;
    let work = work_sized("proxy-done", 16);
    let log = proxy_standin(&work, "done", out);
    let r = answer(&proxy_job(&work, "poll", proxy_ck("training", 16)));
    assert_eq!(r["outputs"]["result"], "out.tar", "{r}");
    let usd = r["facts"]["usd"].as_f64().unwrap();
    assert!((usd - 0.25).abs() < 0.01, "{r}");
    assert_eq!(
        std::fs::metadata(format!("{work}/out.tar")).unwrap().len(),
        out
    );
    assert!(!std::path::Path::new(&format!("{work}/out.tar.0")).exists());
    let log = log.borrow();
    let ranges: Vec<(&str, &str)> = log
        .iter()
        .filter(|q| q["url"] == format!("{PROXY}/out"))
        .map(|q| {
            (
                q["headers"]["range"].as_str().unwrap(),
                q["save_to"].as_str().unwrap(),
            )
        })
        .collect();
    let first = format!("bytes=0-{}", part - 1);
    let second = format!("bytes={part}-{}", out - 1);
    assert_eq!(
        ranges,
        [
            (first.as_str(), "/work/out.tar.0"),
            (second.as_str(), "/work/out.tar.1")
        ]
    );
    assert!(
        log.iter()
            .any(|q| q["method"] == "DELETE" && q["url"] == "https://api.runpod.io/v2/pods/pod7")
    );
    assert!(
        !log.iter()
            .any(|q| q["url"].as_str().unwrap().contains("network-volumes"))
    );
}

#[test]
fn a_failed_training_says_how_its_log_ends_and_removes_the_pod() {
    let work = work_sized("proxy-failed", 16);
    let log = proxy_standin(&work, "failed", 0);
    let r = answer(&proxy_job(&work, "poll", proxy_ck("training", 16)));
    let e = r["error"].as_str().unwrap();
    assert!(e.contains("Traceback: boom"), "{e}");
    assert!(
        log.borrow()
            .iter()
            .any(|q| q["method"] == "DELETE" && q["url"] == "https://api.runpod.io/v2/pods/pod7")
    );
}

#[test]
fn a_job_too_big_for_the_proxy_asks_for_the_s3_keys() {
    let work = work_sized("proxy-big", super::proxy::MAX_BYTES + 1);
    let log = proxy_standin(&work, "down", 0);
    let e = answer(&proxy_job(&work, "start", Value::Null))["error"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(e.contains("Settings › Plugins › RunPod"), "{e}");
    assert!(log.borrow().is_empty(), "nothing made");
}

#[test]
fn check_without_s3_keys_says_none_are_needed() {
    let log = standin_with_catalog(true);
    let r = answer(&proxy_job("/w", "check", Value::Null));
    let out = &r["outputs"];
    assert_eq!(out["ok"], true, "{r}");
    let last = out["checks"].as_array().unwrap().last().unwrap().clone();
    assert_eq!(last["what"], "Transfer");
    assert!(last["detail"].as_str().unwrap().contains("HTTPS proxy"));
    assert!(
        !log.borrow().iter().any(|q| q["method"] == "POST"),
        "no volume made"
    );
    // and the quote has no volume in it
    let _log = standin(false, "RUNNING");
    let q = answer(&proxy_job("/w", "quote", Value::Null));
    assert_eq!(q["outputs"]["usd_per_hour"], 0.69);
}

#[test]
fn stop_in_proxy_mode_removes_the_pod() {
    let log = standin(false, "RUNNING");
    let r = answer(&proxy_job("/w", "stop", proxy_ck("training", 16)));
    assert_eq!(r["outputs"]["stopped"], true, "{r}");
    let log = log.borrow();
    let deleted: Vec<&str> = log
        .iter()
        .filter(|q| q["method"] == "DELETE")
        .map(|q| q["url"].as_str().unwrap())
        .collect();
    assert_eq!(deleted, ["https://api.runpod.io/v2/pods/pod7"]);
}

#[test]
fn spot_without_the_s3_keys_says_what_to_set() {
    let work = work_sized("spot-no-keys", 1000);
    let mut j = proxy_job(&work, "start", Value::Null);
    j["settings"]["spot"] = json!(true);
    let r = answer(&j);
    assert!(r.to_string().contains("S3 keys"), "{r}");
}
