//! Publishing to the Hugging Face Hub, against a stand-in that answers the routes huggingface_hub uses: whoami,
//! repos/create, preupload (the weights through LFS), the LFS batch API and its PUT, the NDJSON commit.

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpListener;
use std::sync::{Arc, Mutex};

use serde_json::{Value, json};

use super::{call, fixture};
use crate::hub;

const TOKEN: &str = "hf_test_write";

#[derive(Default)]
struct Seen {
    created: Vec<Value>,
    uploaded: Vec<(String, usize)>,
    commit: Vec<Value>,
}

fn stand_in() -> (String, Arc<Mutex<Seen>>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let url = format!("http://{}", l.local_addr().unwrap());
    let seen = Arc::new(Mutex::new(Seen::default()));
    let (s2, base) = (seen.clone(), url.clone());
    std::thread::spawn(move || {
        for conn in l.incoming() {
            let Ok(mut c) = conn else { continue };
            let mut r = BufReader::new(c.try_clone().unwrap());
            let mut line = String::new();
            if r.read_line(&mut line).is_err() {
                continue;
            }
            let mut parts = line.split_whitespace();
            let (method, path) = (
                parts.next().unwrap_or("").to_string(),
                parts.next().unwrap_or("").to_string(),
            );
            let (mut len, mut auth) = (0usize, String::new());
            loop {
                let mut h = String::new();
                if r.read_line(&mut h).is_err() || h.trim().is_empty() {
                    break;
                }
                let (k, v) = h.split_once(':').unwrap_or((&h, ""));
                match k.trim().to_ascii_lowercase().as_str() {
                    "content-length" => len = v.trim().parse().unwrap_or(0),
                    "authorization" => auth = v.trim().to_string(),
                    _ => {}
                }
            }
            let mut body = vec![0u8; len];
            let _ = r.read_exact(&mut body);
            let mut s = s2.lock().unwrap();
            let (status, out) = if path.starts_with("/upload/") && method == "PUT" {
                s.uploaded.push((path.clone(), body.len()));
                (200, json!({}))
            } else if auth != format!("Bearer {TOKEN}") {
                (401, json!({"error": "Invalid credentials"}))
            } else if path == "/api/whoami-v2" {
                (200, json!({"name": "someone", "type": "user"}))
            } else if path == "/api/repos/create" {
                s.created.push(serde_json::from_slice(&body).unwrap());
                (200, json!({"url": format!("{base}/someone/x")}))
            } else if path.ends_with("/preupload/main") {
                let v: Value = serde_json::from_slice(&body).unwrap();
                let files: Vec<Value> = v["files"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|f| {
                        let p = f["path"].as_str().unwrap();
                        json!({"path": p, "uploadMode": if p.ends_with(".safetensors") || p.ends_with(".parquet") { "lfs" } else { "regular" }})
                    })
                    .collect();
                (200, json!({"files": files}))
            } else if path.ends_with(".git/info/lfs/objects/batch") {
                let v: Value = serde_json::from_slice(&body).unwrap();
                let objects: Vec<Value> = v["objects"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|o| json!({"oid": o["oid"], "size": o["size"],
                        "actions": {"upload": {"href": format!("{base}/upload/{}", o["oid"].as_str().unwrap()),
                                               "header": {"X-Test": "1"}}}}))
                    .collect();
                (200, json!({"objects": objects}))
            } else if path.ends_with("/commit/main") {
                s.commit = String::from_utf8_lossy(&body)
                    .lines()
                    .map(|l| serde_json::from_str(l).unwrap())
                    .collect();
                (200, json!({"commitOid": "abc123", "commitUrl": "x"}))
            } else {
                (404, json!({}))
            };
            drop(s);
            let text = out.to_string();
            let _ = write!(
                c,
                "HTTP/1.1 {status} X\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{text}",
                text.len()
            );
        }
    });
    (url, seen)
}

#[test]
fn an_adapter_is_published_privately_with_its_card_and_no_answers() {
    let (url, seen) = stand_in();
    let h = fixture("hub").unwrap();
    let st = h.api.store().unwrap();
    // an adapter on disk and in the catalogue (training itself is tested in flow)
    let about = json!({"answers": {"train": 40, "val": 5, "test": 9, "graph": 3},
                       "report": {"before": {"retrieval": {"mrr": 0.2}}, "after": {"retrieval": {"mrr": 0.4, "queries": 5, "candidates": 50}}}});
    crate::adapter::save(
        &h.home(),
        "similar-1",
        "fastembed:sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2",
        4,
        &crate::train::identity(4),
        &about,
    )
    .unwrap();
    crate::store::put_adapter(
        &st,
        "similar-1",
        "fastembed:x",
        4,
        "p",
        &json!({}),
        &json!({}),
    )
    .unwrap();

    let (s, v) = call(&h.api, "GET /api/tune/hub", &[], &[], "");
    assert_eq!(
        (s, v["token_set"].clone()),
        (200, json!(std::env::var("HF_TOKEN").is_ok()))
    );
    // the stand-in's address (a mirror would be set the same way)
    hub::save(
        &h.home(),
        &hub::Setup {
            endpoint: url.clone(),
            ..hub::Setup::default()
        },
    )
    .unwrap();
    let (s, _) = call(
        &h.api,
        "PUT /api/tune/hub",
        &[],
        &[],
        r#"{"token": "wrong"}"#,
    );
    assert_eq!(s, 403);
    let (s, v) = call(
        &h.api,
        "PUT /api/tune/hub",
        &[],
        &[],
        &json!({"token": TOKEN}).to_string(),
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["user"], "someone");
    assert!(!v.to_string().contains(TOKEN));

    let (s, v) = call(
        &h.api,
        "POST /api/tune/adapters/{name}/publish",
        &[("name", "similar-1")],
        &[],
        "{}",
    );
    assert_eq!(s, 200, "{v}");
    assert_eq!(v["repo"], "someone/fusion-similar-1");
    assert_eq!(v["private"], true);
    assert_eq!(v["commit"], "abc123");
    let seen = seen.lock().unwrap();
    assert_eq!(seen.created[0]["private"], true);
    assert_eq!(seen.created[0]["organization"], "someone");
    // the weights through LFS, the rest inline, all in one commit
    assert_eq!(seen.uploaded.len(), 1);
    let kinds: Vec<(String, String)> = seen
        .commit
        .iter()
        .skip(1)
        .map(|l| {
            (
                l["key"].as_str().unwrap().into(),
                l["value"]["path"].as_str().unwrap().into(),
            )
        })
        .collect();
    assert_eq!(
        kinds,
        vec![
            ("lfsFile".into(), "adapter.safetensors".into()),
            ("file".into(), "adapter.json".into()),
            ("file".into(), "README.md".into())
        ]
    );
    let readme = seen.commit[3]["value"]["content"]
        .as_str()
        .unwrap()
        .to_string();
    drop(seen);
    assert!(!readme.is_empty());
    let saved: Value = serde_json::from_slice(
        &fusion_crypt::door::read(
            crate::adapter::folder(&h.home(), "similar-1").join("adapter.json"),
        )
        .unwrap(),
    )
    .unwrap();
    let card = hub::card(&saved, "someone/fusion-similar-1");
    assert!(
        card.contains("base_model: sentence-transformers/paraphrase-multilingual-MiniLM-L12-v2")
    );
    assert!(
        card.contains("| Mean reciprocal rank | 0.200 | 0.400 |"),
        "{card}"
    );
    assert_eq!(hub::b64(card.as_bytes()), readme);

    let (s, _) = call(
        &h.api,
        "POST /api/tune/adapters/{name}/publish",
        &[("name", "similar-1")],
        &[],
        r#"{"repo": "not a repo"}"#,
    );
    assert_eq!(s, 400);
    let (s, _) = call(
        &h.api,
        "POST /api/tune/adapters/{name}/publish",
        &[("name", "nope")],
        &[],
        "{}",
    );
    assert_eq!(s, 404);
}

#[test]
fn a_dataset_is_published_as_parquet_with_its_card() {
    let (url, seen) = stand_in();
    let h = fixture("hub-data").unwrap();
    let st = h.api.store().unwrap();
    hub::save(
        &h.home(),
        &hub::Setup {
            endpoint: url.clone(),
            token: TOKEN.into(),
            user: "someone".into(),
        },
    )
    .unwrap();
    let d = fusion_datasets::store::create(
        &st,
        "garden",
        "Garden \"answers\"",
        Some("When to plant what."),
        None,
        Some("CC-BY-4.0"),
    )
    .unwrap();
    let rows = (0..12)
        .map(|n| {
            (
                fusion_datasets::rows::Row::new(
                    "pair",
                    format!("When do I plant bed {n}?"),
                    "In March.".into(),
                ),
                Some(if n == 0 { "test" } else { "train" }.to_string()),
            )
        })
        .collect();
    fusion_datasets::edit::add(&st, &d, rows, "import", None, "kept").unwrap();
    let at = [("id", "garden"), ("v", "1")];
    let publish = "POST /api/datasets/{id}/versions/{v}/publish";
    let (s, _) = call(&h.api, publish, &at, &[], "{}");
    assert_eq!(s, 403, "only a finished version goes");
    let v = fusion_datasets::store::version(&st, d.id, 1)
        .unwrap()
        .unwrap();
    fusion_datasets::store::freeze(&st, &v, false).unwrap();

    let (s, b) = call(
        &h.api,
        "GET /api/datasets/{id}/versions/{v}/card",
        &at,
        &[],
        "",
    );
    assert_eq!(s, 200, "{b}");
    let card = b["card"].as_str().unwrap();
    for has in [
        "pretty_name: \"Garden \\\"answers\\\"\"",
        "license: cc-by-4.0",
        "- n<1K",
        "  - split: test\n    path: data/test.parquet",
        "| train | 11 |",
        "When to plant what.",
    ] {
        assert!(card.contains(has), "{has} isn't in\n{card}");
    }
    assert!(
        seen.lock().unwrap().created.is_empty(),
        "looking sends nothing"
    );

    let (s, b) = call(&h.api, publish, &at, &[], "{}");
    assert_eq!(s, 200, "{b}");
    assert_eq!(b["repo"], "someone/garden");
    assert_eq!(b["url"], format!("{url}/datasets/someone/garden"));
    let seen = seen.lock().unwrap();
    assert_eq!(seen.created[0]["type"], "dataset");
    assert_eq!(seen.created[0]["private"], true);
    assert_eq!(seen.uploaded.len(), 2);
    let paths: Vec<&str> = seen
        .commit
        .iter()
        .skip(1)
        .filter_map(|l| l["value"]["path"].as_str())
        .collect();
    assert_eq!(
        paths,
        ["data/train.parquet", "data/test.parquet", "README.md"]
    );
}

#[test]
fn base64_is_standard() {
    assert_eq!(hub::b64(b""), "");
    assert_eq!(hub::b64(b"f"), "Zg==");
    assert_eq!(hub::b64(b"fo"), "Zm8=");
    assert_eq!(hub::b64(b"foo"), "Zm9v");
    assert_eq!(hub::b64(b"foobar"), "Zm9vYmFy");
}
