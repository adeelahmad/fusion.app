//! A compute plugin (ADR-041) run end to end through the host: the RunPod plugin built as a WebAssembly
//! module, called the way Fusion calls it ([`Plugins::call_node`]), against a stand-in RunPod on this
//! computer. Checks the job streamed up from its work folder (`body_file`), the result streamed down into it
//! (`save_to`), the settings and secrets handed over, and the pending checkpoint carried between calls.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};

use fusion_plugins::Plugins;
use fusion_plugins::home::{Config, Home};
use serde_json::{Value, json};

use crate::wat::scratch;

const V: &str = "2.17.0";

/// The plugin built for WebAssembly (its own workspace, its own build folder).
fn build(plugin: &str) -> PathBuf {
    let manifest =
        Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("compute/{plugin}/Cargo.toml"));
    let target = PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("compute-wasm");
    let cargo = std::env::var("CARGO").unwrap_or_else(|_| "cargo".into());
    let out = std::process::Command::new(cargo)
        .args([
            "build",
            "--release",
            "--locked",
            "--target",
            "wasm32-wasip1",
            "--manifest-path",
        ])
        .arg(&manifest)
        .arg("--target-dir")
        .arg(&target)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "building {plugin} for wasm32-wasip1 (rustup target add wasm32-wasip1): {}",
        String::from_utf8_lossy(&out.stderr)
    );
    target.join(format!("wasm32-wasip1/release/fusion-{plugin}.wasm"))
}

struct Seen {
    method: String,
    path: String,
    headers: String,
    body: Vec<u8>,
}

/// A stand-in RunPod: its API under /v2 and its S3 store at the root; every request kept.
fn standin(result: Vec<u8>) -> (u16, Arc<Mutex<Vec<Seen>>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let seen: Arc<Mutex<Vec<Seen>>> = Arc::default();
    let s2 = seen.clone();
    std::thread::spawn(move || {
        let mut out_ready = false;
        for conn in l.incoming() {
            let Ok(mut s) = conn else { continue };
            let mut r = BufReader::new(s.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() || line.is_empty() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (method, path) = (
                parts.next().unwrap_or("").to_string(),
                parts.next().unwrap_or("").to_string(),
            );
            let mut headers = String::new();
            let mut len = 0usize;
            loop {
                let mut h = String::new();
                r.read_line(&mut h).unwrap();
                if h == "\r\n" || h.is_empty() {
                    break;
                }
                if let Some(v) = h.to_ascii_lowercase().strip_prefix("content-length:") {
                    len = v.trim().parse().unwrap_or(0);
                }
                headers.push_str(&h);
            }
            let mut body = vec![0u8; len];
            r.read_exact(&mut body).unwrap();
            let (status, reply): (u16, Vec<u8>) = match (method.as_str(), path.as_str()) {
                ("POST", "/v2/network-volumes") => (201, br#"{"id":"vol9"}"#.to_vec()),
                ("PUT", p) if p.ends_with("/job.tar") => (200, Vec::new()),
                ("POST", "/v2/pods") => {
                    // the pod "trains" at once: its result is there on the next look
                    out_ready = true;
                    (201, br#"{"id":"pod9","status":"PROVISIONING"}"#.to_vec())
                }
                ("GET", p) if p.ends_with("/out.tar") => {
                    if out_ready {
                        (200, result.clone())
                    } else {
                        (404, Vec::new())
                    }
                }
                ("DELETE", _) => (204, Vec::new()),
                _ => (500, b"{}".to_vec()),
            };
            s2.lock().unwrap().push(Seen {
                method,
                path,
                headers,
                body,
            });
            let head = format!(
                "HTTP/1.1 {status} X\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                reply.len()
            );
            let _ = s.write_all(head.as_bytes());
            let _ = s.write_all(&reply);
        }
    });
    (port, seen)
}

#[tokio::test]
async fn the_runpod_plugin_trains_through_the_host() {
    let wasm = build("runpod");
    let root = scratch("compute");
    // the plugin's folder, as `make plugins` leaves it, and allowed to reach the stand-in on this computer
    let dir = root.join("runpod");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&wasm, dir.join("train.wasm")).unwrap();
    let yml = std::fs::read_to_string(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("compute/runpod/plugin.yml"),
    )
    .unwrap()
    .replace(
        r#"network: ["api.runpod.io", "*.runpod.io", "*.proxy.runpod.net"]"#,
        r#"network: ["api.runpod.io", "*.runpod.io", "*.proxy.runpod.net", "127.0.0.1"]"#,
    );
    std::fs::write(dir.join("plugin.yml"), yml).unwrap();

    let (port, seen) = standin(b"the trained result".to_vec());
    let home = Home::new(root.join("home"));
    home.link(&dir, V).unwrap();
    let mut c: Config = home.config().unwrap();
    c.settings.insert(
        "runpod".into(),
        json!({"api": format!("http://127.0.0.1:{port}/v2"), "s3": format!("http://127.0.0.1:{port}")})
            .as_object()
            .unwrap()
            .clone(),
    );
    home.save(&c).unwrap();
    for (k, v) in [
        ("api_key", "rk-secret"),
        ("s3_access_key", "ak"),
        ("s3_secret_key", "sk"),
    ] {
        home.set_secret("runpod", k, Some(v)).unwrap();
    }
    let plugins = Plugins::load(home, V);
    assert_eq!(
        plugins.in_group("compute/train"),
        vec![("runpod".to_string(), "train".to_string())]
    );

    let work = root.join("work");
    std::fs::create_dir_all(&work).unwrap();
    let job: Vec<u8> = (0..300_000u32).map(|i| (i % 251) as u8).collect();
    std::fs::write(work.join("job.tar"), &job).unwrap();
    let params = |action: &str| json!({"action": action, "name": "speech-1", "bundle": "job.tar", "command": "sh remote.sh"});

    let r = plugins
        .call_node("runpod", "train", params("start"), None, &work)
        .await
        .unwrap();
    assert_eq!(r.pending, Some(true), "{r:?}");
    let ck: Value = r.checkpoint.unwrap();
    assert_eq!(ck["pod"], "pod9");
    {
        let seen = seen.lock().unwrap();
        let put = seen.iter().find(|s| s.method == "PUT").unwrap();
        assert_eq!(put.path, "/vol9/fusion-speech-1/job.tar");
        assert_eq!(put.body, job, "the job goes up whole, as it is on disk");
        assert!(
            put.headers
                .to_lowercase()
                .contains("authorization: aws4-hmac-sha256 credential=ak/")
        );
        let api = seen.iter().find(|s| s.path == "/v2/pods").unwrap();
        assert!(
            api.headers.contains("rk-secret"),
            "the API key goes to RunPod"
        );
    }

    let r = plugins
        .call_node("runpod", "train", params("poll"), Some(ck), &work)
        .await
        .unwrap();
    assert_eq!(r.outputs.get("result"), Some(&json!("out.tar")), "{r:?}");
    assert_eq!(
        std::fs::read(work.join("out.tar")).unwrap(),
        b"the trained result"
    );
    assert!(!work.join("out.part").exists());
    let seen = seen.lock().unwrap();
    assert!(
        seen.iter()
            .any(|s| s.method == "DELETE" && s.path == "/v2/pods/pod9")
    );
    assert!(
        seen.iter()
            .any(|s| s.method == "DELETE" && s.path == "/v2/network-volumes/vol9")
    );
}

#[test]
fn a_file_outside_the_work_folder_is_refused() {
    let work = scratch("compute-refused");
    for bad in [
        r#"{"url": "http://127.0.0.1:9/x", "body_file": "/work/../etc/passwd"}"#,
        r#"{"url": "http://127.0.0.1:9/x", "save_to": "../x"}"#,
    ] {
        let r = fusion_plugins::net::call(&["127.0.0.1".into()], Some(&work), None, bad.as_bytes());
        assert!(
            r["error"]
                .as_str()
                .unwrap()
                .contains("isn't a file in the work folder"),
            "{r}"
        );
    }
    let r = fusion_plugins::net::call(
        &["127.0.0.1".into()],
        None,
        None,
        br#"{"url": "http://127.0.0.1:9/x", "body_file": "/work/a"}"#,
    );
    assert!(r["error"].as_str().unwrap().contains("work folder"), "{r}");
}

/// A one-request server that answers with the body it got (and its headers, lower-case, in `x-seen`).
fn echo_once() -> (u16, std::thread::JoinHandle<(String, Vec<u8>)>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        let mut r = BufReader::new(s.try_clone().unwrap());
        let mut line = String::new();
        r.read_line(&mut line).unwrap();
        let mut headers = String::new();
        let mut len = 0usize;
        loop {
            let mut h = String::new();
            r.read_line(&mut h).unwrap();
            if h == "\r\n" || h.is_empty() {
                break;
            }
            let lower = h.to_ascii_lowercase();
            if let Some(v) = lower.strip_prefix("content-length:") {
                len = v.trim().parse().unwrap_or(0);
            }
            headers.push_str(&lower);
        }
        let mut body = vec![0u8; len];
        r.read_exact(&mut body).unwrap();
        let head = "HTTP/1.1 200 OK\r\netag: \"part-etag\"\r\ncontent-length: 0\r\nconnection: close\r\n\r\n";
        let _ = s.write_all(head.as_bytes());
        (headers, body)
    });
    (port, h)
}

#[test]
fn a_part_of_a_file_is_sent_with_its_length() {
    let work = scratch("compute-range");
    let data: Vec<u8> = (0..=255u8).cycle().take(10_000).collect();
    std::fs::write(work.join("job.tar"), &data).unwrap();
    let (port, seen) = echo_once();
    let req = json!({"method": "PUT", "url": format!("http://127.0.0.1:{port}/b/k?partNumber=2&uploadId=u"),
                     "body_file": "/work/job.tar", "body_range": [4096, 4096]});
    let r = fusion_plugins::net::call(
        &["127.0.0.1".into()],
        Some(&work),
        None,
        req.to_string().as_bytes(),
    );
    assert_eq!(r["status"], 200, "{r}");
    assert_eq!(r["headers"]["etag"], "\"part-etag\"", "{r}");
    let (headers, body) = seen.join().unwrap();
    assert!(headers.contains("content-length: 4096"), "{headers}");
    assert!(!headers.contains("transfer-encoding"), "{headers}");
    assert_eq!(body, data[4096..8192]);
    // a range past the end is refused before anything is sent
    let req = json!({"method": "PUT", "url": "http://127.0.0.1:9/b/k", "body_file": "/work/job.tar",
                     "body_range": [8192, 4096]});
    let r = fusion_plugins::net::call(
        &["127.0.0.1".into()],
        Some(&work),
        None,
        req.to_string().as_bytes(),
    );
    assert!(
        r["error"].as_str().unwrap().contains("past the file's end"),
        "{r}"
    );
}

#[test]
fn the_items_own_file_is_sent_from_input() {
    let work = scratch("compute-input-work");
    let input = scratch("compute-input-in");
    std::fs::write(input.join("clip.wav"), b"RIFF-not-really").unwrap();
    let (port, seen) = echo_once();
    let req = json!({"method": "PUT", "url": format!("http://127.0.0.1:{port}/b/clip.wav"),
                     "body_file": "/input/clip.wav"});
    let r = fusion_plugins::net::call(
        &["127.0.0.1".into()],
        Some(&work),
        Some(&input),
        req.to_string().as_bytes(),
    );
    assert_eq!(r["status"], 200, "{r}");
    assert_eq!(seen.join().unwrap().1, b"RIFF-not-really");
    // never out of the folder, and not without an input folder
    for (bad, inp) in [
        (
            json!({"url": "http://127.0.0.1:9/x", "body_file": "/input/../clip.wav"}),
            Some(&input),
        ),
        (
            json!({"url": "http://127.0.0.1:9/x", "body_file": "/input/clip.wav"}),
            None,
        ),
    ] {
        let r = fusion_plugins::net::call(
            &["127.0.0.1".into()],
            Some(&work),
            inp.map(|p| p.as_path()),
            bad.to_string().as_bytes(),
        );
        assert!(r["error"].is_string(), "{bad} -> {r}");
    }
}

/// Every compute plugin of this repository builds for WebAssembly, its manifest checks, and it loads with its node
/// in `compute/train` and its secrets kept as secrets (Lambda and Azure ML, 2026-12-07, beside RunPod and AWS).
#[test]
fn every_compute_plugin_builds_checks_and_loads() {
    let root = scratch("compute-all");
    let home = Home::new(root.join("home"));
    let ids = ["runpod", "aws", "lambda", "azure"];
    for id in ids {
        let wasm = build(id);
        let dir = root.join(id);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::copy(&wasm, dir.join("train.wasm")).unwrap();
        std::fs::copy(
            Path::new(env!("CARGO_MANIFEST_DIR")).join(format!("compute/{id}/plugin.yml")),
            dir.join("plugin.yml"),
        )
        .unwrap();
        let p = fusion_plugins::check(&dir, V).unwrap_or_else(|e| panic!("{id}: {e:?}"));
        assert!(!p.secrets().is_empty(), "{id} keeps its keys as secrets");
        home.link(&dir, V).unwrap();
    }
    let plugins = Plugins::load(home, V);
    let mut got: Vec<String> = plugins
        .in_group("compute/train")
        .into_iter()
        .map(|(id, node)| format!("{id}.{node}"))
        .collect();
    got.sort();
    assert_eq!(
        got,
        ["aws.train", "azure.train", "lambda.train", "runpod.train"]
    );
    // The aws plugin's service nodes (ADR-111), each in its group
    let mut s3: Vec<(String, String)> = plugins.in_group("aws/s3");
    s3.sort();
    let s3: Vec<&str> = s3.iter().map(|(_, n)| n.as_str()).collect();
    assert_eq!(
        s3,
        [
            "s3_delete",
            "s3_get",
            "s3_import",
            "s3_list",
            "s3_presign",
            "s3_put"
        ]
    );
    let group = |g: &str| {
        let mut n: Vec<String> = plugins.in_group(g).into_iter().map(|(_, n)| n).collect();
        n.sort();
        n
    };
    assert_eq!(
        group("aws/serverless"),
        ["lambda_invoke", "sfn_describe", "sfn_start"]
    );
    assert_eq!(
        group("aws/dynamodb"),
        ["dynamodb_get", "dynamodb_put", "dynamodb_query"]
    );
    assert_eq!(group("aws/containers"), ["batch_submit", "ecs_run_task"]);
    assert_eq!(
        group("aws/sagemaker"),
        ["sagemaker_process", "sagemaker_transform"]
    );
    let mut messaging: Vec<String> = plugins
        .in_group("aws/messaging")
        .into_iter()
        .map(|(_, n)| n)
        .collect();
    messaging.sort();
    assert_eq!(
        messaging,
        [
            "events_put",
            "sns_publish",
            "sqs_delete",
            "sqs_receive",
            "sqs_send"
        ]
    );
}

/// The OpenAI-compatible fine-tuning plugin (2026-12-07): it builds and loads in `compute/finetune`, and may reach
/// api.openai.com and the host of the address the owner sets, nothing else.
#[test]
fn the_fine_tuning_plugin_reaches_the_server_the_owner_names() {
    let root = scratch("compute-openai");
    let wasm = build("openai");
    let dir = root.join("openai");
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::copy(&wasm, dir.join("finetune.wasm")).unwrap();
    std::fs::copy(
        Path::new(env!("CARGO_MANIFEST_DIR")).join("compute/openai/plugin.yml"),
        dir.join("plugin.yml"),
    )
    .unwrap();
    let home = Home::new(root.join("home"));
    home.link(&dir, V).unwrap();
    let plugins = Plugins::load(home.clone(), V);
    assert_eq!(
        plugins.in_group("compute/finetune"),
        vec![("openai".to_string(), "finetune".to_string())]
    );
    let p = plugins.get("openai").unwrap();
    let (settings, _) = plugins.settings_of(p);
    assert_eq!(
        fusion_plugins::home::network_of(p, &settings),
        ["api.openai.com", "api.openai.com"]
    );
    let mut c: Config = home.config().unwrap();
    c.settings.insert(
        "openai".into(),
        json!({"base_url": "https://My-Resource.openai.azure.com/openai/v1"})
            .as_object()
            .unwrap()
            .clone(),
    );
    home.save(&c).unwrap();
    let plugins = Plugins::load(home, V);
    let p = plugins.get("openai").unwrap();
    let (settings, _) = plugins.settings_of(p);
    let hosts = fusion_plugins::home::network_of(p, &settings);
    assert_eq!(hosts, ["api.openai.com", "my-resource.openai.azure.com"]);
    assert!(
        fusion_plugins::net::check_url(
            &hosts,
            "https://my-resource.openai.azure.com/openai/v1/files"
        )
        .is_ok()
    );
    assert!(fusion_plugins::net::check_url(&hosts, "https://elsewhere.example/v1/files").is_err());

    // a `setting:` host must name a string setting
    let bad = root.join("bad");
    std::fs::create_dir_all(&bad).unwrap();
    std::fs::copy(dir.join("finetune.wasm"), bad.join("finetune.wasm")).unwrap();
    let yml = std::fs::read_to_string(dir.join("plugin.yml"))
        .unwrap()
        .replace("setting:base_url", "setting:nowhere");
    std::fs::write(bad.join("plugin.yml"), yml).unwrap();
    let e = fusion_plugins::check(&bad, V).unwrap_err();
    assert!(format!("{e:?}").contains("setting:nowhere"), "{e:?}");
}
