//! A WebAssembly node's calls out: to its declared hosts only, through the host.

use std::io::{Read, Write};
use std::net::TcpListener;

use fusion_plugins::net::{check_url, host_allowed};
use fusion_plugins::wasm::WasmExec;
use serde_json::{Value, json};

use crate::run::{call, job};
use crate::wat::{module, scratch};

/// A server answering one request with `body`; its port, and what it was sent.
fn serve_once(body: &'static str) -> (u16, std::thread::JoinHandle<String>) {
    let l = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    let h = std::thread::spawn(move || {
        let (mut s, _) = l.accept().unwrap();
        // read the whole request: its head, then as many body bytes as content-length says
        let mut got = Vec::new();
        let mut buf = [0u8; 4096];
        loop {
            let n = s.read(&mut buf).unwrap_or(0);
            got.extend_from_slice(&buf[..n]);
            let text = String::from_utf8_lossy(&got).to_lowercase();
            let done = text.find("\r\n\r\n").is_some_and(|end| {
                let len = text
                    .split("\r\n")
                    .find_map(|l| l.strip_prefix("content-length:"))
                    .and_then(|v| v.trim().parse::<usize>().ok())
                    .unwrap_or(0);
                got.len() >= end + 4 + len
            });
            if n == 0 || done {
                break;
            }
        }
        let reply = format!(
            "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{body}",
            body.len()
        );
        let _ = s.write_all(reply.as_bytes());
        String::from_utf8_lossy(&got).into_owned()
    });
    (port, h)
}

/// A module that sends `request` through `fusion.http` and answers `{"outputs": {"r": <its reply>}}`.
fn caller(request: &str) -> Vec<u8> {
    let body = format!(
        "(local $n i32)
         (call $drain)
         (local.set $n (call $http (i32.const 200) (i32.const {})))
         (local.set $n (call $http_read (i32.const 4000) (local.get $n)))
         (call $write (i32.const 1) (i32.const 3000) (i32.const 16))
         (call $write (i32.const 1) (i32.const 4000) (local.get $n))
         (call $write (i32.const 1) (i32.const 3100) (i32.const 2))",
        request.len()
    );
    module(
        &body,
        &[(200, request), (3000, r#"{"outputs":{"r":"#), (3100, "}}")],
    )
}

#[test]
fn hosts_and_urls() {
    let allowed = vec!["api.example.org".to_string(), "*.amazonaws.com".to_string()];
    assert!(host_allowed(&allowed, "api.example.org"));
    assert!(host_allowed(&allowed, "API.example.org."));
    assert!(host_allowed(&allowed, "s3.us-east-1.amazonaws.com"));
    assert!(!host_allowed(&allowed, "amazonaws.com"));
    assert!(!host_allowed(&allowed, "example.org"));
    assert!(!host_allowed(&allowed, "api.example.org.evil.net"));
    assert!(check_url(&allowed, "https://api.example.org/v1").is_ok());
    assert!(check_url(&allowed, "http://api.example.org/v1").is_err());
    assert!(check_url(&["localhost".into()], "http://localhost:9/x").is_ok());
    assert!(check_url(&allowed, "file:///etc/passwd").is_err());
}

#[tokio::test]
async fn a_module_calls_a_declared_host_and_is_refused_any_other() {
    let root = scratch("net");
    let (port, sent) = serve_once(r#"{"labels": ["cat"]}"#);
    let req = format!(
        r#"{{"method": "POST", "url": "http://127.0.0.1:{port}/detect", "headers": {{"x-key": "k1"}}, "body": "img"}}"#
    );
    let f = root.join("m.wasm");
    std::fs::write(&f, caller(&req)).unwrap();
    let e = WasmExec::new(f.clone(), Some(20.0), None).network(vec!["127.0.0.1".into()]);
    let r = call(&e, &job(&root, None)).await.0.unwrap();
    let got = &r.outputs["r"];
    assert_eq!(got["status"], 200, "{got}");
    let body: Value = serde_json::from_str(got["body"].as_str().unwrap()).unwrap();
    assert_eq!(body, json!({"labels": ["cat"]}));
    let sent = sent.join().unwrap();
    assert!(sent.starts_with("POST /detect"), "{sent}");
    assert!(sent.to_lowercase().contains("x-key: k1"), "{sent}");
    assert!(sent.ends_with("img"), "{sent}");

    // the same module, its plugin declaring no host: refused, and nothing sent
    let e = WasmExec::new(f, Some(20.0), None);
    let r = call(&e, &job(&root, None)).await.0.unwrap();
    assert_eq!(r.outputs["r"]["refused"], true, "{:?}", r.outputs);
    assert!(
        r.outputs["r"]["error"]
            .as_str()
            .unwrap()
            .contains("permissions.network")
    );
}
