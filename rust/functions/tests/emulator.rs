//! A function run end to end through AWS's Runtime Interface Emulator (built from its source, given in
//! `FUSION_TEST_RIE`), with a custom-runtime `bootstrap` in shell, as AWS's own tutorial writes one. The sandbox is
//! this machine's shell ([`fusion_sandbox::HostShell`]); the real thing differs only in the image and the VM.
//! Skipped when `FUSION_TEST_RIE` isn't set.

use std::path::PathBuf;
use std::sync::Arc;
use std::time::Duration;

use fusion_functions::store::{self, Function};
use fusion_functions::{Layout, NOT_FOUND, Pool, TIMED_OUT};
use serde_json::json;

const BOOTSTRAP: &str = r#"#!/bin/sh
api="http://${AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation"
h="${TMPDIR:-.}/fusion-fn-headers.$$"
while true; do
  event=$(curl -sS -f -D "$h" "$api/next") || exit 1
  id=$(grep -Fi Lambda-Runtime-Aws-Request-Id "$h" | tr -d '[:space:]' | cut -d: -f2)
  echo "handling $id with $_HANDLER"
  case "$event" in
    *'"fail"'*) curl -sS -o /dev/null -X POST "$api/$id/error" -H 'Lambda-Runtime-Function-Error-Type: OrderError' \
                  -d '{"errorType": "OrderError", "errorMessage": "no such order", "stackTrace": ["bootstrap line 9"]}' ;;
    *'"crash"'*) exit 3 ;;
    *'"sleep"'*) sleep 3; curl -sS -o /dev/null -X POST "$api/$id/response" -d '"late"' ;;
    *) curl -sS -o /dev/null -X POST "$api/$id/response" -d "{\"got\": $event, \"fn\": \"$AWS_LAMBDA_FUNCTION_NAME\", \"table\": \"$TABLE\"}" ;;
  esac
done
"#;

fn scratch(tag: &str) -> PathBuf {
    let base = std::env::var_os("TMPDIR").map_or_else(std::env::temp_dir, PathBuf::from);
    let d = base.join(format!("ffn-e2e-{tag}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&d);
    let _ = std::fs::create_dir_all(&d);
    d
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_handler_runs_warm_fails_like_lambda_and_times_out() {
    let Some(rie) = std::env::var_os("FUSION_TEST_RIE").map(PathBuf::from) else {
        eprintln!("FUSION_TEST_RIE isn't set: skipped");
        return;
    };
    let home = scratch("run");
    let mut f = Function {
        runtime: "provided.al2023".into(),
        handler: "orders.handle".into(),
        timeout_s: 1,
        idle_s: 2,
        ..Function::default()
    };
    f.env.insert("TABLE".into(), "orders".into());
    assert!(store::save(&home, "orders", &f).is_ok());
    let code = store::code_dir(&home, "orders");
    std::fs::write(code.join("bootstrap"), BOOTSTRAP).unwrap_or_default();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(
            code.join("bootstrap"),
            std::fs::Permissions::from_mode(0o755),
        );
    }
    let pool = Pool::new(
        Some(Arc::new(fusion_sandbox::HostShell)),
        Layout::Host { rie },
    );

    let first = pool.invoke(&home, "orders", &json!({"id": 7})).await;
    let first = first.unwrap_or_else(|e| panic!("first invoke: {e} {}", e.logs));
    assert!(first.cold);
    assert_eq!(
        first.result,
        json!({"got": {"id": 7}, "fn": "orders", "table": "orders"})
    );
    assert!(first.logs.contains("handling"), "{}", first.logs);
    assert!(first.logs.contains("with orders.handle"), "{}", first.logs);

    let arn = "arn:aws:lambda:eu-west-1:123456789012:function:orders:$LATEST";
    let second = pool
        .invoke(&home, arn, &json!({"id": 8}))
        .await
        .unwrap_or_default();
    assert!(!second.cold, "the sandbox stays warm");
    assert_eq!(second.result["got"]["id"], 8);

    let e = pool
        .invoke(&home, "orders", &json!({"fail": true}))
        .await
        .err()
        .unwrap_or_default();
    assert_eq!(
        (e.error_type.as_str(), e.error_message.as_str()),
        ("OrderError", "no such order")
    );
    assert_eq!(e.stack_trace, vec!["bootstrap line 9".to_string()]);

    let e = pool
        .invoke(&home, "orders", &json!({"crash": true}))
        .await
        .err()
        .unwrap_or_default();
    assert_eq!(e.error_type, "Runtime.ExitError", "{e}");
    let after = pool
        .invoke(&home, "orders", &json!({"id": 9}))
        .await
        .unwrap_or_default();
    assert_eq!(
        after.result["got"]["id"], 9,
        "the runtime starts again after a crash"
    );

    let e = pool
        .invoke(&home, "orders", &json!({"sleep": true}))
        .await
        .err()
        .unwrap_or_default();
    assert_eq!(e.error_type, TIMED_OUT, "{e}");
    let fresh = pool
        .invoke(&home, "orders", &json!({"id": 10}))
        .await
        .unwrap_or_default();
    assert!(fresh.cold, "a timeout gives a fresh sandbox");

    // new settings, new sandbox
    f.env.insert("TABLE".into(), "orders-v2".into());
    assert!(store::save(&home, "orders", &f).is_ok());
    let v2 = pool
        .invoke(&home, "orders", &json!({"id": 11}))
        .await
        .unwrap_or_default();
    assert!(v2.cold);
    assert_eq!(v2.result["table"], "orders-v2");

    let e = pool
        .invoke(&home, "nobody", &json!({}))
        .await
        .err()
        .unwrap_or_default();
    assert_eq!(e.error_type, NOT_FOUND);

    // idle for idle_s: stopped
    assert_eq!(pool.warm().await.len(), 1);
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(pool.warm().await.is_empty(), "an idle sandbox stops");
    let _ = std::fs::remove_dir_all(&home);
}

/// A custom runtime that takes a second over each event, says which process ran it, and fails an event's first
/// `fail_first` tries (counted in a file beside the code).
const SLOW: &str = r#"#!/bin/sh
api="http://${AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation"
h="${TMPDIR:-.}/fusion-fn-slow-headers.$$"
while true; do
  event=$(curl -sS -f -D "$h" "$api/next") || exit 1
  id=$(grep -Fi Lambda-Runtime-Aws-Request-Id "$h" | tr -d '[:space:]' | cut -d: -f2)
  echo "ran $event"
  case "$event" in
    *'"flaky"'*) echo x >> "$TRIES"
      if [ "$(wc -l < "$TRIES")" -lt "$WORKS_AT" ]; then
        curl -sS -o /dev/null -X POST "$api/$id/error" -d '{"errorType": "Flaky", "errorMessage": "not yet"}'
        continue
      fi ;;
    *) sleep 1 ;;
  esac
  curl -sS -o /dev/null -X POST "$api/$id/response" -d "{\"pid\": $$}"
done
"#;

fn slow(home: &std::path::Path, f: &Function) {
    assert!(store::save(home, "slow", f).is_ok());
    let boot = store::code_dir(home, "slow").join("bootstrap");
    std::fs::write(&boot, SLOW).unwrap_or_default();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(&boot, std::fs::Permissions::from_mode(0o755));
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn invocations_run_side_by_side_up_to_the_functions_concurrency() {
    let Some(rie) = std::env::var_os("FUSION_TEST_RIE").map(PathBuf::from) else {
        eprintln!("FUSION_TEST_RIE isn't set: skipped");
        return;
    };
    let home = scratch("many");
    let mut f = Function {
        runtime: "provided.al2023".into(),
        timeout_s: 5,
        idle_s: 2,
        concurrency: 2,
        ..Function::default()
    };
    slow(&home, &f);
    let pool = Arc::new(Pool::new(
        Some(Arc::new(fusion_sandbox::HostShell)),
        Layout::Host { rie },
    ));
    let four = |tag: &'static str| {
        let (pool, home) = (pool.clone(), home.clone());
        async move {
            let all: Vec<_> = (0..4)
                .map(|i| {
                    let (pool, home) = (pool.clone(), home.clone());
                    tokio::spawn(async move {
                        let r = pool.invoke(&home, "slow", &json!({tag: i})).await;
                        (i, r)
                    })
                })
                .collect();
            let mut out = Vec::new();
            for t in all {
                if let Ok((i, r)) = t.await {
                    let r = r.unwrap_or_else(|e| panic!("invoke {i}: {e} {}", e.logs));
                    // each sees only what it printed itself
                    assert!(r.logs.contains(&format!("\"{tag}\":{i}")), "{}", r.logs);
                    assert_eq!(r.logs.matches("ran ").count(), 1, "{}", r.logs);
                    out.push(r);
                }
            }
            out
        }
    };
    let pids = |rs: &[fusion_functions::Invoked]| {
        rs.iter()
            .map(|r| r.result["pid"].to_string())
            .collect::<std::collections::BTreeSet<_>>()
    };
    let got = four("a").await;
    assert_eq!(
        (got.len(), pids(&got).len()),
        (4, 2),
        "two sandboxes, two each: {got:?}"
    );
    assert_eq!(got.iter().filter(|r| r.cold).count(), 2);
    assert_eq!(pool.warm().await.len(), 2);
    // warm now: four one-second events in about two seconds, not four
    let started = std::time::Instant::now();
    let again = four("b").await;
    let took = started.elapsed();
    assert_eq!(pids(&again), pids(&got), "the same two sandboxes");
    assert!(took < Duration::from_millis(3500), "{took:?}");

    // one given up half way doesn't leave its sandbox to the next
    let half = tokio::time::timeout(
        Duration::from_millis(300),
        pool.invoke(&home, "slow", &json!({"left": 1})),
    )
    .await;
    assert!(half.is_err());
    assert_eq!(pool.warm().await.len(), 1);

    // stopped: none left; one at a time again when it says so
    pool.stop(&home, "slow").await;
    assert!(pool.warm().await.is_empty());
    f.concurrency = 1;
    slow(&home, &f);
    let one = four("c").await;
    assert_eq!(pids(&one).len(), 1, "{one:?}");
    tokio::time::sleep(Duration::from_secs(5)).await;
    assert!(pool.warm().await.is_empty(), "idle sandboxes stop");
    let _ = std::fs::remove_dir_all(&home);
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_failed_background_call_is_run_again_as_often_as_the_function_says() {
    let Some(rie) = std::env::var_os("FUSION_TEST_RIE").map(PathBuf::from) else {
        eprintln!("FUSION_TEST_RIE isn't set: skipped");
        return;
    };
    let home = scratch("events");
    let tries = home.join("tries");
    let pool = Pool::new(
        Some(Arc::new(fusion_sandbox::HostShell)),
        Layout::Host { rie },
    );
    let waits = [Duration::from_millis(50), Duration::from_millis(50)];
    // (works at this try, retries allowed) -> (tries made, whether it worked)
    for (works_at, retries, made, ok) in [
        (3, 2, 3, true),
        (9, 2, 3, false),
        (2, 0, 1, false),
        (1, 2, 1, true),
    ] {
        let mut f = Function {
            runtime: "provided.al2023".into(),
            timeout_s: 5,
            event_retries: retries,
            ..Function::default()
        };
        f.env.insert("TRIES".into(), tries.to_string_lossy().into());
        f.env.insert("WORKS_AT".into(), works_at.to_string());
        slow(&home, &f);
        let _ = std::fs::remove_file(&tries);
        let _ = std::fs::remove_file(store::dir(&home, "slow").join("logs/events.log"));
        let done = pool
            .event(&home, "slow", &json!({"flaky": 1}), &waits)
            .await;
        let n = std::fs::read_to_string(&tries)
            .unwrap_or_default()
            .lines()
            .count();
        assert_eq!(
            (n, done.is_ok()),
            (made, ok),
            "works at {works_at}, {retries} retries: {done:?}"
        );
        let said = fusion_functions::pool::printed(&home, "slow", 200);
        assert_eq!(said.contains("gave up: Flaky: not yet"), !ok, "{said}");
        assert_eq!(said.contains("again in"), made > 1, "{said}");
    }
    // no function of that name: said once, never tried again
    let none = pool.event(&home, "nobody", &json!({}), &waits).await;
    assert!(none.is_err_and(|e| e.error_type == NOT_FOUND));
    pool.stop(&home, "slow").await;
    let _ = std::fs::remove_dir_all(&home);
}

/// A custom runtime that answers with what its layers put in `/opt` (here: `FUSION_OPT`, the function's `opt/`).
const LAYERED: &str = r#"#!/bin/sh
api="http://${AWS_LAMBDA_RUNTIME_API}/2018-06-01/runtime/invocation"
h="${TMPDIR:-.}/fusion-fn-layer-headers.$$"
while true; do
  curl -sS -f -D "$h" "$api/next" > /dev/null || exit 1
  id=$(grep -Fi Lambda-Runtime-Aws-Request-Id "$h" | tr -d '[:space:]' | cut -d: -f2)
  greeting=$(cat "$FUSION_OPT/share/greeting.txt")
  tool=$("$FUSION_OPT/bin/tool")
  curl -sS -o /dev/null -X POST "$api/$id/response" -d "{\"greeting\": \"$greeting\", \"tool\": \"$tool\"}"
done
"#;

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_function_sees_its_layers_in_order() {
    let Some(rie) = std::env::var_os("FUSION_TEST_RIE").map(PathBuf::from) else {
        eprintln!("FUSION_TEST_RIE isn't set: skipped");
        return;
    };
    let home = scratch("layers");
    let base = home.join("base-src");
    let patch = home.join("patch-src");
    for (dir, files) in [
        (
            &base,
            vec![
                ("share/greeting.txt", "hello from a layer"),
                ("bin/tool", "#!/bin/sh\necho v1\n"),
            ],
        ),
        (&patch, vec![("bin/tool", "#!/bin/sh\necho v2\n")]),
    ] {
        for (p, text) in files {
            let path = dir.join(p);
            let _ = std::fs::create_dir_all(path.parent().unwrap_or(dir));
            let _ = std::fs::write(&path, text);
            #[cfg(unix)]
            {
                use std::os::unix::fs::PermissionsExt as _;
                let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o755));
            }
        }
    }
    assert!(fusion_functions::layers::put_dir(&home, "base", &base).is_ok());
    assert!(fusion_functions::layers::put_dir(&home, "patch", &patch).is_ok());
    let f = Function {
        runtime: "provided.al2023".into(),
        handler: String::new(),
        layers: vec!["base".into(), "patch".into()],
        ..Function::default()
    };
    assert!(store::save(&home, "greeter", &f).is_ok());
    let code = store::code_dir(&home, "greeter");
    std::fs::write(code.join("bootstrap"), LAYERED).unwrap_or_default();
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt as _;
        let _ = std::fs::set_permissions(
            code.join("bootstrap"),
            std::fs::Permissions::from_mode(0o755),
        );
    }
    let pool = Pool::new(
        Some(Arc::new(fusion_sandbox::HostShell)),
        Layout::Host { rie },
    );
    let r = pool.invoke(&home, "greeter", &json!({})).await;
    let r = r.unwrap_or_else(|e| panic!("invoke: {e} {}", e.logs));
    assert_eq!(
        r.result,
        json!({"greeting": "hello from a layer", "tool": "v2"}),
        "the later layer's file wins"
    );
    // a layer's new content: a fresh sandbox with it
    let _ = std::fs::write(patch.join("bin/tool"), "#!/bin/sh\necho v3\n");
    assert!(fusion_functions::layers::put_dir(&home, "patch", &patch).is_ok());
    let r = pool
        .invoke(&home, "greeter", &json!({}))
        .await
        .unwrap_or_default();
    assert!(r.cold);
    assert_eq!(r.result["tool"], "v3");
    pool.stop(&home, "greeter").await;
    let _ = std::fs::remove_dir_all(&home);
}
