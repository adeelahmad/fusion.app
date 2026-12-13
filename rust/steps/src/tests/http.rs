//! The HTTP executor against a stand-in server: answers as data and text, templates filled (percent-encoded in the
//! URL, values kept whole in JSON bodies), the input as the body, headers; each failure in its class (429 with
//! Retry-After, 5xx and 408, a timeout, other 4xx, a body too big, JSON that isn't); redirects followed only to allowed
//! addresses; nowhere flows.json's http_allow doesn't name; the rules, the lanes and flows.json's check of them.

use std::sync::Arc;

use fusion_config::Result;
use fusion_flow::step::Values;
use fusion_flow::{FailureClass, ResourceView};
use serde_json::{Map, Value, json};

use super::fake::{Answer, Fake, Got, Script};
use super::{Kept, dir, env_for, fail, fixture, os, run_step};
use crate::http::{self, Allow};

fn server() -> Script {
    Arc::new(|g: &Got| {
        let path = g.path.split('?').next().unwrap_or("");
        match path {
            "/json" => Answer::json(200, &json!({"ok": true, "path": g.path})),
            "/text" => Answer::text(200, "text/plain", "plain words"),
            "/echo" => Answer::json(
                200,
                &json!({"method": g.method, "type": g.header("content-type"), "auth": g.header("authorization"),
                        "key": g.header("idempotency-key"), "other_key": g.header("x-request-key"),
                        "body": String::from_utf8_lossy(&g.body)}),
            ),
            "/429" => Answer::text(429, "text/plain", "slow down").header("Retry-After", "9"),
            "/500" => Answer::text(500, "text/plain", "oops"),
            "/408" => Answer::text(408, "text/plain", "too slow"),
            "/404" => Answer::text(404, "text/plain", "nothing here"),
            "/slow" => Answer::text(200, "text/plain", "late").after(3000),
            "/redirect-in" => {
                Answer::text(302, "text/plain", "").header("Location", "/json?from=redirect")
            }
            "/redirect-out" => {
                Answer::text(302, "text/plain", "").header("Location", "http://203.0.113.9/x")
            }
            "/see-other" => Answer::text(303, "text/plain", "").header("Location", "/echo"),
            "/big" => Answer::text(200, "text/plain", &"b".repeat(5000)),
            "/notjson" => Answer::text(200, "application/json", "{broken"),
            _ => Answer::text(404, "text/plain", "no route"),
        }
    })
}

fn view() -> ResourceView {
    let mut facts = std::collections::BTreeMap::new();
    facts.insert(
        "title".to_string(),
        fusion_flow::Fact {
            value: json!("A day & a night"),
            source: fusion_flow::FactSource::Embedded,
        },
    );
    ResourceView {
        id: 5,
        kind: "document".into(),
        name: Some("day.txt".into()),
        facts,
        ..ResourceView::default()
    }
}

fn input(v: Value) -> Values {
    Values::from([("input".to_string(), v)])
}

fn class_of(
    r: &std::result::Result<fusion_flow::StepOutputs, fusion_flow::StepError>,
) -> (FailureClass, String) {
    match r {
        Ok(o) => (
            FailureClass::Cancelled,
            format!("went through: {:?}", o.values),
        ),
        Err(e) => (e.class.clone(), e.kind.clone()),
    }
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn requests_and_their_answers() -> Result<()> {
    let fake = Fake::start(server());
    let d = dir("http")?;
    let (home, api) = fixture(&d)?;
    std::fs::write(
        home.join("flows.json"),
        json!({"http_allow": [format!("127.0.0.1:{}", fake.port)]}).to_string(),
    )
    .map_err(os)?;
    let env = env_for(&api, &d);
    let step = http::steps()
        .into_iter()
        .next()
        .ok_or_else(|| fail("no http.request"))?;
    let kept = Kept::default();
    let r = view();
    let base = fake.url.clone();
    let go = |params: Value, inputs: Values| {
        let (step, env, r, kept) = (step.clone(), &env, &r, &kept);
        async move { run_step(&*step, env, r, params, inputs, kept).await }
    };

    // GET: JSON as data; text as text
    let out = go(json!({"url": format!("{base}/json")}), Values::new())
        .await
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["ok"], json!(true));
    assert_eq!(out.values["status"]["status"], json!(200));
    let out = go(json!({"url": format!("{base}/text")}), Values::new())
        .await
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (out.values["data"].clone(), out.values["text"].clone()),
        (json!("plain words"), json!("plain words"))
    );
    // the URL's values percent-encoded; the resource's facts by name
    let out = go(
        json!({"url": format!("{base}/json?q={{input.q}}&t={{resource.title}}&r={{resource.ref}}")}),
        input(json!({"q": "a b&c"})),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.values["data"]["path"],
        json!("/json?q=a%20b%26c&t=A%20day%20%26%20a%20night&r=x5")
    );
    // a URL that comes in whole is used as it is
    let out = go(
        json!({"url": "{input}"}),
        input(json!(format!("{base}/json?x=1"))),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["path"], json!("/json?x=1"));

    // POST: the input as the body (JSON); a JSON body whose placeholders keep their values; text; headers
    let out = go(
        json!({"method": "POST", "url": format!("{base}/echo")}),
        input(json!({"a": 1})),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (
            out.values["data"]["type"].clone(),
            out.values["data"]["body"].clone()
        ),
        (json!("application/json"), json!("{\"a\":1}"))
    );
    let out = go(
        json!({"method": "POST", "url": format!("{base}/echo"),
               "body": {"text": "{input.t}", "n": "{input.n}", "said": "{input.t} twice"},
               "headers": {"Authorization": "Bearer {input.token}"}}),
        input(json!({"t": "hi \"there\"", "n": 3, "token": "tok-1"})),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let sent: Value = serde_json::from_str(out.values["data"]["body"].as_str().unwrap_or(""))
        .unwrap_or(Value::Null);
    assert_eq!(
        sent,
        json!({"text": "hi \"there\"", "n": 3, "said": "hi \"there\" twice"})
    );
    assert_eq!(out.values["data"]["auth"], json!("Bearer tok-1"));
    let out = go(
        json!({"method": "PUT", "url": format!("{base}/echo"), "body": "name={resource.name}"}),
        Values::new(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (
            out.values["data"]["method"].clone(),
            out.values["data"]["type"].clone(),
            out.values["data"]["body"].clone()
        ),
        (
            json!("PUT"),
            json!("text/plain; charset=utf-8"),
            json!("name=day.txt")
        )
    );

    // a change carries the item's idempotency key, the same on every try; a read carries none; the node's own header
    // wins; another header name; none at all
    let key =
        fusion_flow::step::idempotency_key(&fusion_flow::RunId("test-run".into()), "n", 1, "");
    for _ in 0..2 {
        let out = go(
            json!({"method": "POST", "url": format!("{base}/echo"), "body": "x"}),
            Values::new(),
        )
        .await
        .map_err(|e| fail(e.to_string()))?;
        assert_eq!(out.values["data"]["key"], json!(key));
    }
    assert_eq!(key.len(), 32);
    let out = go(json!({"url": format!("{base}/echo")}), Values::new())
        .await
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["key"], Value::Null);
    let out = go(
        json!({"method": "DELETE", "url": format!("{base}/echo"), "headers": {"idempotency-key": "mine-{input}"}}),
        input(json!("7")),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["key"], json!("mine-7"));
    let out = go(
        json!({"method": "PATCH", "url": format!("{base}/echo"), "body": "x", "idempotency_header": "X-Request-Key"}),
        Values::new(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (
            out.values["data"]["key"].clone(),
            out.values["data"]["other_key"].clone()
        ),
        (Value::Null, json!(key))
    );
    let out = go(
        json!({"method": "PUT", "url": format!("{base}/echo"), "body": "x", "idempotency_header": ""}),
        Values::new(),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["key"], Value::Null);

    // refusals of the node's own making
    let got = go(
        json!({"url": format!("{base}/echo"), "body": "x"}),
        Values::new(),
    )
    .await;
    assert_eq!(
        class_of(&got),
        (FailureClass::Permanent, "template".to_string())
    );
    let got = go(
        json!({"url": format!("{base}/echo"), "headers": {"X": "{input}"}}),
        input(json!("a\r\nInjected: 1")),
    )
    .await;
    assert_eq!(
        class_of(&got),
        (FailureClass::Permanent, "template".to_string())
    );
    let got = go(
        json!({"url": format!("{base}/json?q={{input.nope}}")}),
        Values::new(),
    )
    .await;
    assert_eq!(
        class_of(&got),
        (FailureClass::Permanent, "template".to_string())
    );

    // failures by status, time and size
    let cases: Vec<(Value, FailureClass, &str)> = vec![
        (
            json!({"url": format!("{base}/429")}),
            FailureClass::RateLimited { retry_after_s: 9 },
            "http 429",
        ),
        (
            json!({"url": format!("{base}/500")}),
            FailureClass::Transient,
            "http 500",
        ),
        (
            json!({"url": format!("{base}/408")}),
            FailureClass::Transient,
            "http 408",
        ),
        (
            json!({"url": format!("{base}/404")}),
            FailureClass::Permanent,
            "http 404",
        ),
        (
            json!({"url": format!("{base}/slow"), "timeout_s": 0.5}),
            FailureClass::Transient,
            "timeout",
        ),
        (
            json!({"url": format!("{base}/big"), "max_bytes": 1000}),
            FailureClass::Permanent,
            "too big",
        ),
        (
            json!({"url": format!("{base}/notjson"), "parse": "json"}),
            FailureClass::Permanent,
            "not json",
        ),
        (
            json!({"url": "http://127.0.0.1:9/x"}),
            FailureClass::Permanent,
            "not allowed",
        ),
        (
            json!({"url": format!("{base}/redirect-out")}),
            FailureClass::Permanent,
            "not allowed",
        ),
    ];
    for (params, class, kind) in cases {
        let started = std::time::Instant::now();
        let got = go(params.clone(), Values::new()).await;
        assert_eq!(class_of(&got), (class, kind.to_string()), "{params}");
        assert!(
            started.elapsed().as_secs_f64() < 2.5,
            "{params}: {:?}",
            started.elapsed()
        );
    }
    let out = go(json!({"url": format!("{base}/notjson")}), Values::new())
        .await
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.values["data"],
        json!("{broken"),
        "auto: not JSON after all, so text"
    );
    // redirects to allowed addresses are followed; a 303 after a POST is a GET
    let out = go(json!({"url": format!("{base}/redirect-in")}), Values::new())
        .await
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["path"], json!("/json?from=redirect"));
    assert!(
        out.values["status"]["url"]
            .as_str()
            .is_some_and(|u| u.ends_with("/json?from=redirect"))
    );
    let out = go(
        json!({"method": "POST", "url": format!("{base}/see-other")}),
        input(json!({"a": 1})),
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["data"]["method"], json!("GET"));

    // nowhere at all until flows.json says
    std::fs::remove_file(home.join("flows.json")).map_err(os)?;
    let got = go(json!({"url": format!("{base}/json")}), Values::new()).await;
    assert_eq!(
        class_of(&got),
        (FailureClass::Permanent, "not allowed".to_string())
    );
    if let Err(e) = &got {
        assert!(e.message.contains("http_allow"), "{}", e.message);
    }

    // its lane is its server's; it acts, so it isn't memoized
    assert_eq!(
        step.lane(&json!({"url": "https://API.example.com/v1/{input.id}"})),
        "remote:http:api.example.com"
    );
    assert_eq!(
        step.lane(&json!({"url": "http://127.0.0.1:8188/prompt"})),
        "remote:http:127.0.0.1:8188"
    );
    assert_eq!(step.lane(&json!({"url": "{input.url}"})), "remote:http");
    assert_eq!(
        step.lane(&json!({"url": "https://{input.host}/x"})),
        "remote:http"
    );
    assert!(!step.spec().memo);
    Ok(())
}

#[test]
fn where_requests_may_go() -> Result<()> {
    let list: Vec<String> = [
        "api.example.com",
        "localhost:8188",
        "*.example.org",
        "https://hooks.example.net/flows/",
        "http://[::1]:9000",
        "foo/bar",
        "",
        "ftp://x.com",
    ]
    .iter()
    .map(|s| s.to_string())
    .collect();
    let (allow, bad) = Allow::parse(&list);
    assert_eq!(bad.len(), 3, "{bad:?}");
    let ok = |url: &str| http::target(url).is_ok_and(|t| allow.allows(&t));
    assert!(ok("https://api.example.com/v1/x") && ok("http://API.example.com:8080/"));
    assert!(ok("http://localhost:8188/prompt") && !ok("http://localhost:8189/"));
    assert!(
        ok("https://a.example.org/")
            && ok("https://b.a.example.org/x")
            && !ok("https://example.org/")
    );
    assert!(ok("https://hooks.example.net/flows/1") && !ok("https://hooks.example.net/other"));
    assert!(!ok("http://hooks.example.net/flows/1"), "another scheme");
    assert!(ok("http://[::1]:9000/a") && !ok("http://[::1]:9001/a"));
    assert!(!ok("https://api.example.com.evil.net/"));
    // the user part of a URL is never its host
    assert!(!ok("http://api.example.com@evil.net/"));
    assert_eq!(
        http::target("http://api.example.com@evil.net/x").map(|t| t.host),
        Ok("evil.net".to_string())
    );
    let (any, _) = Allow::parse(&["*".to_string()]);
    assert!(http::target("http://anything.at.all:1/").is_ok_and(|t| any.allows(&t)));
    assert!(http::target("http://x.com/").is_ok_and(|t| !Allow::default().allows(&t)));

    // redirects resolved against the address that answered
    let t = http::target("https://a.com:8443/one/two?x=1").map_err(fail)?;
    assert_eq!(http::resolve(&t, "/three"), "https://a.com:8443/three");
    assert_eq!(http::resolve(&t, "four"), "https://a.com:8443/one/four");
    assert_eq!(http::resolve(&t, "//b.com/x"), "https://b.com/x");
    assert_eq!(http::resolve(&t, "http://c.com/"), "http://c.com/");

    // templates: braces, paths into the values, encoding in URLs only
    let v = json!({"input": {"a": "x y", "list": [1, {"b": "z"}]}, "resource": {"ref": "m3"}});
    assert_eq!(
        http::fill("{input.a}/{input.list.1.b}", &v, false),
        Ok("x y/z".to_string())
    );
    assert_eq!(
        http::fill("{{x}} {input.a}", &v, true),
        Ok("{x} x%20y".to_string())
    );
    assert!(http::fill("{input.missing}", &v, false).is_err());

    // flows.json refuses an entry that isn't a rule
    let d = dir("http-settings")?;
    let mut bad = Map::new();
    bad.insert(
        "http_allow".into(),
        json!(["ok.example.com", "not a host/"]),
    );
    assert!(crate::settings::save(&d.0, &bad).is_err_and(|e| e.contains("http_allow")));
    let mut good = Map::new();
    good.insert(
        "http_allow".into(),
        json!(["ok.example.com", "localhost:8188"]),
    );
    let s = crate::settings::save(&d.0, &good).map_err(fail)?;
    assert_eq!(s.http_allow, ["ok.example.com", "localhost:8188"]);
    assert!(crate::settings::load(&d.0).http_allow.len() == 2);
    Ok(())
}
