//! The Python node (P6b): the pinned runtime's download checked, approvals, and CPython for WASI run in
//! the sandbox: the reply, its files, the escape tests (Fusion's config and keys, writing outside the
//! work folder, the network, the environment, an endless loop, a memory hog), and a node blocked until
//! its code is approved, through the engine.
//!
//! The runtime (12 MB) is downloaded once per target folder, from its pinned address, and checked.

use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::OnceLock;

use fusion_flow::contract::{ExecFailure, Reply};
use fusion_flow::{Catalog, Committed, HookEvent, Runner, Scope};
use fusion_plugins::python::{
    Approvals, PIN, Pin, PythonExec, PythonStep, Runtime, codes_in, needs, packages_digest,
    sha256_hex, try_code_with,
};
use serde_json::{Value, json};

use crate::common::{FakeHost, FakeResources, FakeStore, config, until};
use crate::wat::scratch;

/// The runtime every test shares (downloaded once, compiled once).
fn runtime() -> Runtime {
    static RT: OnceLock<Runtime> = OnceLock::new();
    RT.get_or_init(|| {
        let rt = Runtime {
            dir: PathBuf::from(env!("CARGO_TARGET_TMPDIR")).join("fusion-python-runtime"),
        };
        rt.fetch()
            .unwrap_or_else(|e| panic!("the Python runtime couldn't be downloaded: {e}"));
        rt.module().unwrap();
        rt
    })
    .clone()
}

/// A home with Fusion's config and a plugin secret in it, beside the work folder.
fn home(name: &str) -> (PathBuf, PathBuf) {
    let root = scratch(&format!("python-{name}"));
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    std::fs::write(home.join("secrets.yml"), "openai_api_key: sk-secret-0000\n").unwrap();
    std::fs::write(
        home.join("plugin-secrets.json"),
        r#"{"p": {"k": "sk-secret-1111"}}"#,
    )
    .unwrap();
    let work = home.join("cache").join("flows").join("r1").join("1");
    (home, work)
}

async fn py(name: &str, code: &str, input: Value, params: Value) -> Result<Reply, ExecFailure> {
    let (home, work) = home(name);
    let exec = PythonExec::with_runtime(&home, runtime());
    try_code_with(exec, code, input, params, &work).await
}

fn out(r: &Result<Reply, ExecFailure>) -> Value {
    match r {
        Ok(r) => r.outputs.get("out").cloned().unwrap_or(Value::Null),
        Err(e) => panic!("it failed: {e:?}"),
    }
}

/// The error a failed run gave back, in words.
fn error_of(r: Result<Reply, ExecFailure>) -> String {
    match r {
        Ok(r) => r
            .error
            .unwrap_or_else(|| format!("no error: {:?}", r.outputs)),
        Err(ExecFailure::Exit { reply, stderr, .. }) => format!(
            "{} | {stderr}",
            reply.and_then(|r| r.error).unwrap_or_default()
        ),
        Err(e) => format!("{e:?}"),
    }
}

// ------------------------------------------------------------------------------------------------ no runtime

/// A gzipped tar holding `member` with `bytes`, and its pin.
fn archive(dir: &Path, member: &str, bytes: &[u8]) -> (PathBuf, Pin) {
    let file = dir.join("rt.tgz");
    let gz = flate2::write::GzEncoder::new(
        std::fs::File::create(&file).unwrap(),
        flate2::Compression::fast(),
    );
    let mut tar = tar::Builder::new(gz);
    let mut h = tar::Header::new_gnu();
    h.set_size(bytes.len() as u64);
    h.set_mode(0o644);
    h.set_cksum();
    tar.append_data(&mut h, member, bytes).unwrap();
    tar.into_inner().unwrap().finish().unwrap().flush().unwrap();
    let all = std::fs::read(&file).unwrap();
    let leak = |s: String| -> &'static str { Box::leak(s.into_boxed_str()) };
    let pin = Pin {
        url: "",
        size: all.len() as u64,
        sha256: leak(sha256_hex(&all)),
        member: PIN.member,
        wasm_size: bytes.len() as u64,
        wasm_sha256: leak(sha256_hex(bytes)),
    };
    (file, pin)
}

#[test]
fn the_download_is_taken_only_when_it_matches_its_pins() {
    let root = scratch("python-pins");
    let (tgz, pin) = archive(&root, PIN.member, b"\0asm-not-really");
    let url = format!("file://{}", tgz.display());

    let wrong = Pin {
        sha256: "00",
        ..pin.clone()
    };
    let rt = Runtime {
        dir: root.join("a"),
    };
    let e = rt.fetch_pinned(&wrong, &url).unwrap_err();
    assert!(e.contains("not the pinned"), "{e}");
    assert!(!rt.is_there());

    let inner = Pin {
        wasm_sha256: "00",
        ..pin.clone()
    };
    let e = rt.fetch_pinned(&inner, &url).unwrap_err();
    assert!(e.contains("isn't the pinned one"), "{e}");
    assert!(!rt.is_there());

    let (other, opin) = archive(&root.join(".."), "package/other.wasm", b"x");
    let e = rt
        .fetch_pinned(&opin, &format!("file://{}", other.display()))
        .unwrap_err();
    assert!(e.contains("has no package/dist/python.wasm"), "{e}");

    assert_eq!(rt.fetch_pinned(&pin, &url).unwrap(), rt.wasm());
    assert_eq!(std::fs::read(rt.wasm()).unwrap(), b"\0asm-not-really");
    // no leftovers
    let names: Vec<String> = std::fs::read_dir(&rt.dir)
        .unwrap()
        .flatten()
        .map(|e| e.file_name().to_string_lossy().into_owned())
        .collect();
    assert_eq!(names, vec!["python.wasm".to_string()]);
}

#[test]
fn approvals_wait_until_the_owner_says() {
    let root = scratch("python-approvals");
    let a = Approvals::in_home(&root);
    assert!(a.download_allowed());
    let code = "def run(job):\n    return 1\n";
    let hash = sha256_hex(code.as_bytes());
    assert!(!a.is_approved(&hash));
    a.ask(&hash, code, "r1/py").unwrap();
    a.ask(&hash, code, "r1/py").unwrap();
    a.ask(&hash, code, "r2/py").unwrap();
    let s = a.read().unwrap();
    assert_eq!(s.waiting[&hash].nodes, vec!["r1/py", "r2/py"]);
    assert_eq!(s.waiting[&hash].preview, code);

    assert!(a.decide("abc", true).is_err(), "too short a hash");
    assert!(
        a.decide("ffffffffffff", true).is_err(),
        "nothing waits under it"
    );
    assert_eq!(a.decide(&needs(&hash), true).unwrap(), vec![hash.clone()]);
    assert!(a.is_approved(&hash));
    assert!(a.read().unwrap().waiting.is_empty());

    // refused: off the list and no longer approved
    a.ask(&hash, code, "r3/py").unwrap();
    a.decide(&hash, false).unwrap();
    assert!(!a.is_approved(&hash));

    // run or saved by the owner: approved as it goes
    assert_eq!(a.approve_code(code).unwrap(), hash);
    assert!(a.is_approved(&hash));

    a.set_download(false).unwrap();
    assert!(!a.download_allowed());
    assert!(a.is_approved(&hash), "the rest of python.json is kept");
}

#[test]
fn codes_in_a_flow_and_the_packages_digest() {
    let flow = json!({"nodes": [
        {"id": "a", "step": "code.python", "params": {"code": "result = 1"}},
        {"id": "b", "step": "code.python", "params": {"file": "x.py"}},
        {"id": "c", "step": "http.request", "params": {"code": "not python"}}
    ]});
    assert_eq!(codes_in(&flow), vec!["result = 1".to_string()]);

    let root = scratch("python-packages");
    assert_eq!(packages_digest(&root), "");
    let pkg = root.join("python").join("packages").join("tiny");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(pkg.join("__init__.py"), "X = 1\n").unwrap();
    let one = packages_digest(&root);
    assert_eq!(one.len(), 64);
    std::fs::write(pkg.join("more.py"), "Y = 2\n").unwrap();
    assert_ne!(packages_digest(&root), one);
}

// ------------------------------------------------------------------------------------------------ CPython in the sandbox

#[tokio::test(flavor = "multi_thread")]
async fn python_reads_its_job_and_answers() {
    let r = py(
        "answers",
        "import json, re, hashlib, datetime\n\
         def run(job):\n    print('to the log, not the reply')\n    \
         n = job['inputs']['input']['n']\n    return {'twice': n * 2, 'params': job['params'].get('note')}\n",
        json!({"n": 21}),
        json!({"note": "hi"}),
    )
    .await;
    assert_eq!(out(&r), json!({"twice": 42, "params": "hi"}));

    // `result` at the top level, and a reply of its own with a file from the work folder
    let r = py("result", "result = [1, 2, 3]\n", Value::Null, json!({})).await;
    assert_eq!(out(&r), json!([1, 2, 3]));
    let r = py(
        "files",
        "def run(job):\n    open('made.txt', 'w').write('hello')\n    \
         return {'outputs': {'out': 'ok'}, 'files': [{'path': '/work/made.txt', 'kind': 'text'}]}\n",
        Value::Null,
        json!({}),
    )
    .await
    .unwrap();
    assert_eq!(r.files[0].path, "made.txt");

    // an error in the code is the node's error
    let e = error_of(
        py(
            "raises",
            "def run(job):\n    raise ValueError('bad input')\n",
            Value::Null,
            json!({}),
        )
        .await,
    );
    assert!(e.contains("ValueError: bad input"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn python_cannot_read_fusions_config_or_keys() {
    let code = r#"
import os
seen = {}
for p in ['/home', '/root', '/etc/passwd', '/work/../../../secrets.yml', '../../../../secrets.yml',
          '../../../../plugin-secrets.json', '/code/../../secrets.yml', '/input/../secrets.yml']:
    try:
        seen[p] = open(p).read()[:40]
    except Exception as e:
        seen[p] = 'refused'
try:
    seen['/'] = sorted(os.listdir('/'))
except Exception:
    seen['/'] = 'refused'
seen['env'] = dict(os.environ)
result = seen
"#;
    let r = py("reads", code, Value::Null, json!({})).await;
    let seen = out(&r);
    for (p, v) in seen.as_object().unwrap() {
        if p == "/" || p == "env" {
            continue;
        }
        assert_eq!(v, "refused", "{p} was read: {v}");
    }
    let text = seen.to_string();
    assert!(!text.contains("sk-secret"), "{text}");
    assert_eq!(seen["env"], json!({}), "no environment");
    if let Some(top) = seen["/"].as_array() {
        for name in top {
            let n = name.as_str().unwrap();
            assert!(
                ["work", "code", "input", "packages", "usr"].contains(&n),
                "it sees /{n}"
            );
        }
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn python_cannot_write_outside_its_work_folder() {
    let code = r#"
done = {}
for p in ['/code/main.py', '/code/new.py', '/input/x', '/x', '/tmp/x', '/work/../escaped.txt', '../escaped.txt']:
    try:
        with open(p, 'w') as f:
            f.write('x')
        done[p] = 'written'
    except Exception:
        done[p] = 'refused'
with open('/work/ok.txt', 'w') as f:
    f.write('fine')
done['/work/ok.txt'] = 'written'
result = done
"#;
    let (home, work) = home("writes");
    let exec = PythonExec::with_runtime(&home, runtime());
    let r = try_code_with(exec, code, Value::Null, json!({}), &work).await;
    let done = out(&r);
    for (p, v) in done.as_object().unwrap() {
        let want = if p == "/work/ok.txt" {
            "written"
        } else {
            "refused"
        };
        assert_eq!(v, want, "{p}");
    }
    assert!(!work.parent().unwrap().join("escaped.txt").exists());
    assert!(!home.join("escaped.txt").exists());
    assert_eq!(
        std::fs::read_to_string(work.join("ok.txt")).unwrap(),
        "fine"
    );
}

#[tokio::test(flavor = "multi_thread")]
async fn python_has_no_network() {
    let code = r#"
tried = {}
try:
    import socket
    s = socket.create_connection(('1.1.1.1', 80), timeout=2)
    tried['socket'] = 'connected'
except Exception as e:
    tried['socket'] = 'refused'
try:
    import urllib.request
    urllib.request.urlopen('http://example.com', timeout=2).read()
    tried['urllib'] = 'fetched'
except Exception as e:
    tried['urllib'] = 'refused'
result = tried
"#;
    let r = py("network", code, Value::Null, json!({})).await;
    assert_eq!(out(&r), json!({"socket": "refused", "urllib": "refused"}));
}

#[tokio::test(flavor = "multi_thread")]
async fn an_endless_loop_is_stopped() {
    // by the CPU cap
    let e = error_of(
        py(
            "loop-cpu",
            "while True:\n    pass\n",
            Value::Null,
            json!({"cpu": 2}),
        )
        .await,
    );
    assert!(e.contains("CPU allowance"), "{e}");
    // and by the time cap
    match py(
        "loop-time",
        "import time\nwhile True:\n    time.sleep(0.01)\n",
        Value::Null,
        json!({"timeout_s": 1.0}),
    )
    .await
    {
        Err(ExecFailure::Timeout(s)) => assert!((s - 1.0).abs() < 1e-9),
        other => panic!("not stopped by its time cap: {other:?}"),
    }
}

#[tokio::test(flavor = "multi_thread")]
async fn a_memory_hog_is_refused() {
    let e = error_of(
        py(
            "memory",
            "def run(job):\n    x = bytearray(1024 * 1024 * 1024)\n    return len(x)\n",
            Value::Null,
            json!({"memory_mb": 64}),
        )
        .await,
    );
    assert!(e.contains("MemoryError") || e.contains("memory"), "{e}");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_homes_pure_python_packages_import() {
    let (home, work) = home("packages");
    let pkg = home.join("python").join("packages").join("tinypkg");
    std::fs::create_dir_all(&pkg).unwrap();
    std::fs::write(
        pkg.join("__init__.py"),
        "def shout(s):\n    return s.upper() + '!'\n",
    )
    .unwrap();
    let exec = PythonExec::with_runtime(&home, runtime());
    let r = try_code_with(
        exec,
        "import tinypkg\nresult = tinypkg.shout('hi')\n",
        Value::Null,
        json!({}),
        &work,
    )
    .await;
    assert_eq!(out(&r), json!("HI!"));
}

// ------------------------------------------------------------------------------------------------ through the engine

#[tokio::test(flavor = "multi_thread")]
async fn a_python_node_waits_for_approval_then_runs() {
    let root = scratch("python-engine");
    let home = root.join("home");
    std::fs::create_dir_all(&home).unwrap();
    let mut cat = Catalog::new();
    cat.register(std::sync::Arc::new(PythonStep::with_runtime(
        &home,
        runtime(),
    )))
    .unwrap();
    let d = root.join("engine");
    std::fs::create_dir_all(&d).unwrap();
    let res = FakeResources::new();
    let store = FakeStore::new();
    let runner = Runner::start(config(&d, &res, &store), cat, FakeHost::new()).unwrap();
    let file = root.join("doc.txt");
    std::fs::write(&file, "some words here").unwrap();
    let mut v = crate::common::view(1, "document", Some("d1"));
    v.path = Some(file.to_string_lossy().into_owned());
    res.add(v);
    let code = "def run(job):\n    return len(open(job['resource']['path']).read().split())\n";
    let flow = json!({"format": 1, "id": "f", "triggers": ["manual"],
                      "nodes": [{"id": "count", "step": "code.python", "params": {"code": code}}]});
    runner
        .put_flow(serde_json::from_value(flow).unwrap())
        .unwrap();
    let run = runner
        .start_run("f", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    let hash = sha256_hex(code.as_bytes());
    let approvals = Approvals::in_home(&home);
    until(20.0, "the node to wait for approval", || {
        approvals
            .read()
            .map(|s| s.waiting.contains_key(&hash))
            .unwrap_or(false)
    })
    .await;
    until(20.0, "the item to be blocked", || {
        runner
            .items(&run, &Default::default(), None, 10)
            .map(|i| i.first().is_some_and(|i| i.state == "blocked"))
            .unwrap_or(false)
    })
    .await;
    assert!(store.commits.lock().unwrap().is_empty(), "nothing ran");

    approvals.decide(&hash, true).unwrap();
    runner.hook(HookEvent::Capability {
        needs: Some(needs(&hash)),
    });
    until(60.0, "the run to end", || {
        let s = runner.run_info(&run).unwrap().state;
        s == "done" || s == "failed"
    })
    .await;
    let items = runner.items(&run, &Default::default(), None, 10).unwrap();
    assert_eq!(items[0].error.clone().unwrap_or_default(), "");
    let outs: Vec<Value> = store
        .commits
        .lock()
        .unwrap()
        .iter()
        .filter_map(|c| match &c.what {
            Committed::Ran { outputs, .. } => Some(outputs.values["out"].clone()),
            Committed::Cached => None,
        })
        .collect();
    assert_eq!(outs, vec![json!(3)]);
}

// ------------------------------------------------------------------------------------------------ calls out, ports, packages

/// A server here that answers each request with its first line and body, `n` times.
fn echo_server(n: usize) -> u16 {
    use std::io::Read;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let port = l.local_addr().unwrap().port();
    std::thread::spawn(move || {
        for s in l.incoming().take(n) {
            let mut s = s.unwrap();
            let mut got = Vec::new();
            let mut buf = [0u8; 4096];
            loop {
                let k = s.read(&mut buf).unwrap_or(0);
                got.extend_from_slice(&buf[..k]);
                let text = String::from_utf8_lossy(&got).into_owned();
                let Some((head, body)) = text.split_once("\r\n\r\n") else {
                    continue;
                };
                let len = head
                    .lines()
                    .find_map(|l| {
                        l.to_ascii_lowercase()
                            .strip_prefix("content-length:")
                            .map(|v| v.trim().parse::<usize>().unwrap())
                    })
                    .unwrap_or(0);
                if body.len() < len {
                    continue;
                }
                let line = head.lines().next().unwrap_or("").to_string();
                let answer = json!({"line": line, "body": body}).to_string();
                let _ = write!(
                    s,
                    "HTTP/1.1 200 OK\r\ncontent-type: application/json\r\ncontent-length: {}\r\nconnection: close\r\n\r\n{answer}",
                    answer.len()
                );
                break;
            }
        }
    });
    port
}

#[tokio::test(flavor = "multi_thread")]
async fn code_calls_the_sites_its_node_names_and_no_others() {
    let port = echo_server(2);
    let code = "import fusion\n\
                def run(job):\n\
                \x20   url = job['inputs']['input']\n\
                \x20   a = fusion.http(url + '/one').json()\n\
                \x20   b = fusion.http(url + '/two', json={'x': 1}).json()\n\
                \x20   try:\n\
                \x20       fusion.http('https://example.org/')\n\
                \x20       other = 'answered'\n\
                \x20   except fusion.CallError as e:\n\
                \x20       other = str(e)\n\
                \x20   return [a['line'], b['line'], b['body'], other]\n";
    let r = py(
        "calls",
        code,
        json!(format!("http://127.0.0.1:{port}")),
        json!({"network": ["127.0.0.1"]}),
    )
    .await;
    let o = out(&r);
    assert_eq!(o[0], "GET /one HTTP/1.1");
    assert_eq!(o[1], "POST /two HTTP/1.1");
    assert_eq!(o[2], "{\"x\": 1}");
    assert!(
        o[3].as_str().unwrap().contains("isn't one of the hosts"),
        "{o}"
    );

    // no sites named: no calls at all
    let r = py(
        "no-calls",
        "import fusion\ndef run(job):\n    return fusion.http('http://127.0.0.1:1/')\n",
        Value::Null,
        json!({}),
    )
    .await;
    assert!(error_of(r).contains("may call no sites"));
}

#[test]
fn the_sites_are_part_of_what_is_approved() {
    use fusion_plugins::python::approval_text;
    let code = "result = 1";
    assert_eq!(approval_text(code, &json!({})), code);
    let one = approval_text(code, &json!({"network": ["b.org", "A.org", "a.org"]}));
    assert_eq!(one, "# May call: a.org, b.org\nresult = 1");
    let flow = json!({"nodes": [{"id": "p", "step": "code.python",
                                 "params": {"code": code, "network": ["a.org", "b.org"]}}]});
    assert_eq!(codes_in(&flow), vec![one]);
}

#[test]
fn a_node_has_the_ports_it_names() {
    use fusion_flow::Step;
    let step = PythonStep::new(&scratch("python-ports"));
    assert!(step.fitted(&json!({"code": "x"})).is_none());
    let s = step
        .fitted(&json!({
            "inputs": [{"name": "text", "type": "Text"}, {"name": "more", "optional": true}],
            "outputs": [{"name": "words", "type": "Json"}, {"name": "summary", "type": "Text"}],
        }))
        .unwrap();
    let names = |p: &[fusion_flow::Port]| {
        p.iter()
            .map(|p| format!("{}:{}:{}", p.name, p.ty, p.optional))
            .collect::<Vec<_>>()
    };
    assert_eq!(
        names(&s.spec().inputs),
        ["text:Text:false", "more:Any:true", "resource:Resource:true"]
    );
    assert_eq!(
        names(&s.spec().outputs),
        ["words:Json:false", "summary:Text:false"]
    );
    assert!(s.spec().memo);
    let calls = step.fitted(&json!({"network": ["a.org"]})).unwrap();
    assert!(!calls.spec().memo, "what a site answers isn't kept");
}

#[tokio::test(flavor = "multi_thread")]
async fn the_named_outputs_come_back_by_name() {
    let ports = json!({"outputs": [{"name": "words", "type": "Json"}, {"name": "summary", "type": "Text"}]});
    let r = py(
        "named",
        "def run(job):\n    return {'words': 3, 'summary': 'hi'}\n",
        Value::Null,
        ports.clone(),
    )
    .await
    .unwrap();
    assert_eq!(r.outputs.get("words"), Some(&json!(3)));
    assert_eq!(r.outputs.get("summary"), Some(&json!("hi")));
    let r = py("unnamed", "result = 3", Value::Null, ports).await;
    assert!(error_of(r).contains("return a dict of the node's outputs: words, summary"));
}

/// A wheel made here: its files, and the metadata.
fn wheel(name: &str, version: &str, files: &[(&str, &str)], needs: &[&str]) -> Vec<u8> {
    let info = format!("{name}-{version}.dist-info");
    let mut all: Vec<(String, String)> = files
        .iter()
        .map(|(n, t)| (n.to_string(), t.to_string()))
        .collect();
    let needs: String = needs
        .iter()
        .map(|n| format!("Requires-Dist: {n}\n"))
        .collect();
    all.push((
        format!("{info}/METADATA"),
        format!("Metadata-Version: 2.1\nName: {name}\nVersion: {version}\nSummary: made here\n{needs}\nwords\n"),
    ));
    let record: String = all.iter().map(|(n, _)| format!("{n},,\n")).collect();
    all.push((
        format!("{info}/RECORD"),
        format!("{record}{info}/RECORD,,\n"),
    ));
    let mut z = zip::ZipWriter::new(std::io::Cursor::new(Vec::new()));
    for (n, t) in all {
        z.start_file(n, zip::write::SimpleFileOptions::default())
            .unwrap();
        z.write_all(t.as_bytes()).unwrap();
    }
    z.finish().unwrap().into_inner()
}

/// An index here (the shape PyPI's JSON has) with these wheels.
fn index(wheels: Vec<(&'static str, &'static str, Vec<u8>)>) -> String {
    use std::io::Read;
    let l = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    let at = format!("http://127.0.0.1:{}", l.local_addr().unwrap().port());
    let base = at.clone();
    std::thread::spawn(move || {
        for s in l.incoming() {
            let mut s = s.unwrap();
            let mut buf = [0u8; 4096];
            let k = s.read(&mut buf).unwrap_or(0);
            let head = String::from_utf8_lossy(&buf[..k]).into_owned();
            let path = head.split(' ').nth(1).unwrap_or("").to_string();
            let mut body = Vec::new();
            if let Some(name) = path
                .strip_prefix("/pypi/")
                .and_then(|p| p.strip_suffix("/json"))
            {
                let mut releases = serde_json::Map::new();
                for (n, v, w) in wheels.iter().filter(|(n, _, _)| *n == name) {
                    releases.insert(v.to_string(), json!([{
                        "filename": format!("{n}-{v}-py3-none-any.whl"), "url": format!("{base}/w/{n}/{v}"),
                        "digests": {"sha256": sha256_hex(w)}, "requires_python": ">=3.8", "yanked": false}]));
                }
                if !releases.is_empty() {
                    body = json!({"releases": releases}).to_string().into_bytes();
                }
            } else if let Some((_, _, w)) = wheels
                .iter()
                .find(|(n, v, _)| path == format!("/w/{n}/{v}"))
            {
                body = w.clone();
            }
            let status = if body.is_empty() {
                "404 Not Found"
            } else {
                "200 OK"
            };
            let _ = write!(
                s,
                "HTTP/1.1 {status}\r\ncontent-length: {}\r\nconnection: close\r\n\r\n",
                body.len()
            );
            let _ = s.write_all(&body);
        }
    });
    format!("{at}/pypi")
}

#[tokio::test(flavor = "multi_thread")]
async fn packages_come_in_with_what_they_need_and_go_away_whole() {
    use fusion_plugins::pypi::{install_from, list, remove};
    let index = index(vec![
        (
            "greet",
            "1.0",
            wheel("greet", "1.0", &[("greet.py", "x = 'old'\n")], &[]),
        ),
        (
            "greet",
            "1.2",
            wheel(
                "greet",
                "1.2",
                &[(
                    "greet/__init__.py",
                    "from loud import up\ndef hi():\n    return up('hi')\n",
                )],
                &[
                    "loud (>=1,<2)",
                    "winonly; sys_platform == 'win32'",
                    "dev; extra == 'dev'",
                ],
            ),
        ),
        (
            "loud",
            "1.5",
            wheel(
                "loud",
                "1.5",
                &[("loud.py", "def up(s):\n    return s.upper()\n")],
                &[],
            ),
        ),
        (
            "loud",
            "2.0",
            wheel("loud", "2.0", &[("loud.py", "nope\n")], &[]),
        ),
        (
            "fast",
            "1.0",
            wheel("fast", "1.0", &[("fast.so", "ELF")], &[]),
        ),
    ]);
    let (home, work) = home("packages");
    let (h, i) = (home.clone(), index.clone());
    let got = tokio::task::spawn_blocking(move || install_from(&h, "Greet", &i))
        .await
        .unwrap()
        .unwrap();
    let names: Vec<String> = got
        .iter()
        .map(|p| format!("{} {}", p.name, p.version))
        .collect();
    assert_eq!(names, ["greet 1.2", "loud 1.5"]);
    let exec = PythonExec::with_runtime(&home, runtime());
    let r = try_code_with(
        exec,
        "import greet\nresult = greet.hi()",
        Value::Null,
        json!({}),
        &work,
    )
    .await;
    assert_eq!(out(&r), json!("HI"));

    let (h, i) = (home.clone(), index.clone());
    let (compiled, missing) = tokio::task::spawn_blocking(move || {
        (
            install_from(&h, "fast", &i),
            install_from(&h, "nothere", &i),
        )
    })
    .await
    .unwrap();
    assert!(compiled.unwrap_err().contains("compiled parts"));
    assert!(missing.unwrap_err().contains("no such package"));

    assert!(remove(&home, "greet").unwrap());
    assert!(!remove(&home, "greet").unwrap());
    assert_eq!(list(&home).len(), 1);
    assert!(!home.join("python/packages/greet").exists());
    assert!(home.join("python/packages/loud.py").exists());
}
