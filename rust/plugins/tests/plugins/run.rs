//! Nodes run: WebAssembly in the sandbox, outside programs once allowed, secrets, and a plugin of a home
//! through the engine.

use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

use fusion_flow::contract::{Exec, ExecFailure, Job, failure};
use fusion_flow::{Catalog, Committed, FailureClass, Readiness, Runner, Scope};
use fusion_plugins::program::{ProgramExec, needs};
use fusion_plugins::wasm::WasmExec;
use fusion_plugins::{Home, Plugins};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

use crate::common::{FakeHost, FakeResources, FakeStore, config, until};
use crate::wat::{answering, folder, module, scratch};

const V: &str = "2.17.0";

pub fn job(root: &Path, resource: Option<&Path>) -> Job {
    let plugin = root.join("plugin");
    std::fs::create_dir_all(&plugin).unwrap();
    serde_json::from_value(json!({
        "node": "n", "kind": "plugin.p.n", "run": "r1", "item": 1, "attempt": 1,
        "resource": {"id": 1, "kind": "document", "path": resource.map(|p| p.to_string_lossy().into_owned())},
        "inputs": {}, "params": {}, "settings": {"k": "v"},
        "dir": plugin.to_string_lossy(), "work": root.join("work").to_string_lossy(),
    }))
    .unwrap()
}

fn wasm(root: &Path, bytes: Vec<u8>, timeout: f64, memory_mb: Option<u64>) -> WasmExec {
    let f = root.join("m.wasm");
    std::fs::write(&f, bytes).unwrap();
    WasmExec::new(f, Some(timeout), memory_mb)
}

pub async fn call(
    e: &dyn Exec,
    job: &Job,
) -> (Result<fusion_flow::contract::Reply, ExecFailure>, Vec<f64>) {
    let seen = Mutex::new(Vec::new());
    let r = e
        .call(job, &CancellationToken::new(), &|p| {
            seen.lock().unwrap().push(p)
        })
        .await;
    (r, seen.into_inner().unwrap())
}

#[tokio::test]
async fn a_module_reads_its_job_and_answers() {
    let root = scratch("answers");
    let e = wasm(
        &root,
        answering(r#"{"outputs": {"text": "Hello"}, "cost": 0.25}"#),
        10.0,
        None,
    );
    let (r, progress) = call(&e, &job(&root, None)).await;
    let r = r.unwrap();
    assert_eq!(r.outputs["text"], "Hello");
    assert_eq!(r.cost, Some(0.25));
    assert_eq!(progress, vec![0.5]);
    assert_eq!(e.ready(), Readiness::Ready);
}

#[tokio::test]
async fn a_module_writes_in_its_work_folder_and_reads_the_items_file() {
    let root = scratch("files");
    let input = root.join("media").join("in.txt");
    std::fs::create_dir_all(input.parent().unwrap()).unwrap();
    std::fs::write(&input, "words").unwrap();
    let reply = r#"{"files": [{"path": "/work/made.txt", "kind": "text"}]}"#;
    // in.txt opened in /input (fd 5) or exit 7; made.txt made in /work (fd 3) and written, or exit 8
    let body = format!(
        "(call $drain)
         (if (call $open (i32.const 5) (i32.const 200) (i32.const 6) (i32.const 0) (i64.const 2))
           (then (call $proc_exit (i32.const 7))))
         (if (call $open (i32.const 3) (i32.const 210) (i32.const 8) (i32.const 1) (i64.const 64))
           (then (call $proc_exit (i32.const 8))))
         (call $write (i32.load (i32.const 40)) (i32.const 220) (i32.const 2))
         (call $write (i32.const 1) (i32.const 300) (i32.const {}))",
        reply.len()
    );
    let m = module(
        &body,
        &[
            (200, "in.txt"),
            (210, "made.txt"),
            (220, "hi"),
            (300, reply),
        ],
    );
    let e = wasm(&root, m, 10.0, None);
    let j = job(&root, Some(&input));
    let r = call(&e, &j).await.0.unwrap();
    assert_eq!(r.files[0].path, "made.txt");
    assert_eq!(
        std::fs::read_to_string(root.join("work/made.txt")).unwrap(),
        "hi"
    );
    // the item's file is left as it was, and the call's input folder is gone
    assert_eq!(std::fs::read_to_string(&input).unwrap(), "words");
    assert!(!PathBuf::from(format!("{}-input", j.work)).exists());
}

#[tokio::test]
async fn a_module_cant_leave_its_folders() {
    let root = scratch("escape");
    std::fs::write(root.join("secret.txt"), "keys").unwrap();
    let ok = r#"{"outputs": {}}"#;
    // each path must be refused (a non-zero errno), or it exits 9
    let tries = [
        (3, "../secret.txt", 0, 2), // up out of /work
        (3, "/etc/passwd", 0, 2),   // an absolute path
        (4, "new.txt", 1, 64),      // a file made in the read-only plugin folder
        (5, "../work/x", 1, 64),    // out of /input
    ];
    for (fd, path, oflags, rights) in tries {
        let body = format!(
            "(call $drain)
             (if (i32.eqz (call $open (i32.const {fd}) (i32.const 200) (i32.const {}) (i32.const {oflags}) (i64.const {rights})))
               (then (call $proc_exit (i32.const 9))))
             (call $write (i32.const 1) (i32.const 300) (i32.const {}))",
            path.len(),
            ok.len()
        );
        let e = wasm(&root, module(&body, &[(200, path), (300, ok)]), 10.0, None);
        let r = call(&e, &job(&root, None)).await.0;
        assert!(r.is_ok(), "{path}: {r:?}");
    }
    assert!(!root.join("plugin/new.txt").exists());
}

#[tokio::test]
async fn time_memory_and_cancel_caps() {
    let root = scratch("caps");
    let spin = module("(loop $l (br $l))", &[]);
    let started = Instant::now();
    let r = call(&wasm(&root, spin.clone(), 0.3, None), &job(&root, None))
        .await
        .0;
    assert_eq!(r.unwrap_err(), ExecFailure::Timeout(0.3));
    assert!(started.elapsed() < Duration::from_secs(5));

    let e = wasm(&root, spin, 60.0, None);
    let cancel = CancellationToken::new();
    let c2 = cancel.clone();
    tokio::spawn(async move {
        tokio::time::sleep(Duration::from_millis(200)).await;
        c2.cancel();
    });
    let started = Instant::now();
    let r = e.call(&job(&root, None), &cancel, &|_| {}).await;
    assert_eq!(r.unwrap_err(), ExecFailure::Cancelled);
    assert!(started.elapsed() < Duration::from_secs(3));

    // a 1 MiB cap: growing by 100 pages (6.4 MiB) is refused, and it gives up
    let hog = module(
        "(if (i32.eq (memory.grow (i32.const 100)) (i32.const -1)) (then unreachable))",
        &[],
    );
    let r = call(&wasm(&root, hog, 10.0, Some(1)), &job(&root, None))
        .await
        .0;
    match r.unwrap_err() {
        ExecFailure::Exit {
            code: None, reply, ..
        } => {
            let e = reply.unwrap().error.unwrap();
            assert!(e.contains("the module stopped"), "{e}");
        }
        other => panic!("{other:?}"),
    }
}

#[tokio::test]
async fn exits_and_bad_answers() {
    let root = scratch("exits");
    let reply = r#"{"error": "busy", "retry": true}"#;
    let body = format!(
        "(call $write (i32.const 1) (i32.const 300) (i32.const {})) (call $proc_exit (i32.const 3))",
        reply.len()
    );
    let r = call(
        &wasm(&root, module(&body, &[(300, reply)]), 10.0, None),
        &job(&root, None),
    )
    .await
    .0
    .unwrap_err();
    assert!(
        matches!(&r, ExecFailure::Exit { code: Some(3), .. }),
        "{r:?}"
    );
    let e = failure(r);
    assert_eq!(
        (e.class, e.message.as_str()),
        (FailureClass::Transient, "busy")
    );

    let r = call(
        &wasm(&root, answering("not json"), 10.0, None),
        &job(&root, None),
    )
    .await
    .0;
    assert!(matches!(r, Err(ExecFailure::BadReply(_))), "{r:?}");
    // a module that isn't one: missing, then not compiling
    let e = WasmExec::new(root.join("none.wasm"), None, None);
    assert!(matches!(e.ready(), Readiness::Blocked(_)));
    assert!(matches!(
        call(&e, &job(&root, None)).await.0,
        Err(ExecFailure::Missing(_))
    ));
}

#[cfg(unix)]
#[tokio::test]
async fn an_outside_program_runs_only_once_allowed() {
    use std::os::unix::fs::PermissionsExt;
    let root = scratch("program");
    let script = root.join("greet.sh");
    std::fs::write(
        &script,
        "#!/bin/sh\ncat > /dev/null\necho 'progress 0.5' >&2\n\
         if [ -n \"$FUSION_PLUGIN_TEST_KEY\" ]; then leak=yes; else leak=no; fi\n\
         printf '{\"outputs\": {\"text\": \"env %s\"}}' \"$leak\"\n",
    )
    .unwrap();
    std::fs::set_permissions(&script, std::fs::Permissions::from_mode(0o755)).unwrap();
    // SAFETY: set before any other thread of this test reads the environment; no other test reads it
    unsafe { std::env::set_var("FUSION_PLUGIN_TEST_KEY", "k") };
    let allowed: fusion_plugins::program::Allowed = Default::default();
    let e = ProgramExec::new(
        "greet",
        vec![script.to_string_lossy().into_owned()],
        root.clone(),
        Some(10.0),
        allowed.clone(),
    );
    assert_eq!(e.ready(), Readiness::Blocked(needs("greet")));
    let r = call(&e, &job(&root, None)).await.0;
    assert_eq!(
        r.unwrap_err(),
        ExecFailure::Missing("plugin:greet:programs".into())
    );
    allowed.write().unwrap().insert("greet".into());
    assert_eq!(e.ready(), Readiness::Ready);
    let (r, progress) = call(&e, &job(&root, None)).await;
    assert_eq!(r.unwrap().outputs["text"], "env no");
    assert_eq!(progress, vec![0.5]);

    let slow = ProgramExec::new(
        "greet",
        vec!["sleep".into(), "30".into()],
        root.clone(),
        Some(0.3),
        allowed,
    );
    let started = Instant::now();
    assert_eq!(
        call(&slow, &job(&root, None)).await.0.unwrap_err(),
        ExecFailure::Timeout(0.3)
    );
    assert!(started.elapsed() < Duration::from_secs(5));
}

const EXTRACT: &str = r#"
id: reader
settings:
  api_key: {type: secret, label: API key}
  lang: {type: string, default: en}
nodes:
  - id: read
    role: extract
    wasm: read.wasm
    inputs: {resource: Resource}
    outputs: {text: Text}
"#;

#[tokio::test]
async fn secrets_go_in_the_job_and_are_blanked_out_of_what_comes_back() {
    let root = scratch("secrets");
    let home = Home::new(root.join("home"));
    let said = r#"{"error": "the key sk-test-12345 was refused"}"#;
    folder(
        &home.plugins_dir(),
        "reader",
        EXTRACT,
        &[("read.wasm", answering(said))],
    );
    home.set_secret("reader", "api_key", Some("sk-test-12345"))
        .unwrap();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        let mode = std::fs::metadata(home.secrets_file())
            .unwrap()
            .permissions()
            .mode();
        assert_eq!(mode & 0o777, 0o600);
    }
    let ps = Plugins::load(home.clone(), V);
    let (settings, _) = ps.settings_of(ps.get("reader").unwrap());
    assert_eq!(settings, json!({"lang": "en", "api_key": "sk-test-12345"}));
    assert_eq!(
        ps.describe()["plugins"][0]["secrets_set"],
        json!(["api_key"])
    );
    let (_, err) = run_one(&root, ps).await;
    assert!(err.contains("the key ••• was refused"), "{err}");
    assert!(!err.contains("sk-test"), "{err}");
}

/// The one node of the home's plugin, run on one resource; what it committed, and the item's error.
async fn run_one(root: &Path, ps: Plugins) -> (Vec<fusion_flow::StepOutputs>, String) {
    let mut cat = Catalog::new();
    let mut kind = String::new();
    for s in ps.steps() {
        kind = s.spec().kind.clone();
        cat.register(s).unwrap();
    }
    let d = root.join("engine");
    std::fs::create_dir_all(&d).unwrap();
    let res = FakeResources::new();
    let store = FakeStore::new();
    let runner = Runner::start(config(&d, &res, &store), cat, FakeHost::new()).unwrap();
    let file = root.join("doc.txt");
    std::fs::write(&file, "words").unwrap();
    let mut v = crate::common::view(1, "document", Some("d1"));
    v.path = Some(file.to_string_lossy().into_owned());
    res.add(v);
    let flow = json!({"format": 1, "id": "f", "triggers": ["manual"],
                      "nodes": [{"id": "read", "step": kind}]});
    runner
        .put_flow(serde_json::from_value(flow).unwrap())
        .unwrap();
    let run = runner
        .start_run("f", Scope::Ids { ids: vec![1] }, Default::default())
        .unwrap();
    until(20.0, "the run to end", || {
        let s = runner.run_info(&run).unwrap().state;
        s == "done" || s == "failed"
    })
    .await;
    let items = runner.items(&run, &Default::default(), None, 10).unwrap();
    let outs = store
        .commits
        .lock()
        .unwrap()
        .iter()
        .filter_map(|c| match &c.what {
            Committed::Ran { outputs, .. } => Some((**outputs).clone()),
            Committed::Cached => None,
        })
        .collect();
    (outs, items[0].error.clone().unwrap_or_default())
}

#[tokio::test]
async fn a_webassembly_plugin_runs_end_to_end_through_the_engine() {
    let root = scratch("e2e");
    let home = Home::new(root.join("home"));
    let reply = r#"{"outputs": {"text": "words"}, "texts": [{"kind": "body", "text": "words", "lang": "en"}], "facts": {"lang": "en"}, "files": [{"path": "/work/t.txt", "kind": "thumb"}]}"#;
    // reads the item's file name from nowhere: it opens doc.txt in /input, writes t.txt in /work
    let body = format!(
        "(call $drain)
         (if (call $open (i32.const 5) (i32.const 200) (i32.const 7) (i32.const 0) (i64.const 2))
           (then (call $proc_exit (i32.const 7))))
         (drop (call $open (i32.const 3) (i32.const 210) (i32.const 5) (i32.const 1) (i64.const 64)))
         (call $write (i32.const 1) (i32.const 300) (i32.const {}))",
        reply.len()
    );
    let m = module(&body, &[(200, "doc.txt"), (210, "t.txt"), (300, reply)]);
    folder(&home.plugins_dir(), "reader", EXTRACT, &[("read.wasm", m)]);
    let (outs, err) = run_one(&root, Plugins::load(home, V)).await;
    assert_eq!(err, "");
    let o = &outs[0];
    assert_eq!(o.values["text"], Value::String("words".into()));
    assert_eq!(o.texts[0].text, "words");
    assert_eq!(o.facts[0].data["lang"], "en");
    assert_eq!(o.derivatives[0].kind, "thumb");
    let _ = Arc::new(());
}
