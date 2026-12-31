//! The LLM executors against a stand-in model server (OpenAI's chat completions, streamed, with usage when asked;
//! Anthropic's messages; Ollama's /api/show): answers as text and as JSON checked against a schema (mended once, or
//! failed), each failure in its class (429 with Retry-After, the provider's rate limit in a stream, 5xx, timeouts, a
//! stream cut off or stalled, 4xx, a refused key, a missing model or key or endpoint, a server that isn't running:
//! blocked on `<server>:down`), the gate's limit held with more
//! asking at once, map and reduce as the workflows do (parts that fit an Ollama's own context, a map going on from its
//! checkpoint, rounds of merging), answers citing passages, endpoints from Settings › Ask, lanes and memo extras.

use std::collections::HashMap;
use std::sync::atomic::Ordering;
use std::sync::{Arc, Mutex};

use fusion_config::Result;
use fusion_flow::step::{Step, StepEnv, Values};
use fusion_flow::{FailureClass, ResourceView, Resources};
use fusion_resources::engine::{self, CatalogueResources};
use serde_json::{Value, json};

use super::fake::{Answer, Body, Fake, Got, Script};
use super::{Dir, Kept, dir, env_for, fail, fixture, model_turn, os, reconfigure, run_step};
use crate::llm;

fn text_of(m: &Value) -> String {
    match &m["content"] {
        Value::String(t) => t.clone(),
        Value::Array(parts) => parts
            .iter()
            .filter_map(|p| p["text"].as_str())
            .collect::<Vec<_>>()
            .join(""),
        _ => String::new(),
    }
}

fn piece(v: &Value) -> Vec<u8> {
    format!("data: {v}\n\n").into_bytes()
}

/// An OpenAI-style streamed answer, in small pieces, with its usage last when it was asked for.
pub fn sse(answer: &str, model: &str, usage: Option<(usize, usize)>) -> Answer {
    let chars: Vec<char> = answer.chars().collect();
    let mut pieces: Vec<(u64, Vec<u8>)> = chars
        .chunks(8)
        .map(|c| {
            let text: String = c.iter().collect();
            (
                0,
                piece(
                    &json!({"model": model, "choices": [{"index": 0, "delta": {"content": text}}]}),
                ),
            )
        })
        .collect();
    pieces.push((
        0,
        piece(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})),
    ));
    if let Some((p, c)) = usage {
        pieces.push((
            0,
            piece(&json!({"choices": [], "usage": {"prompt_tokens": p, "completion_tokens": c, "total_tokens": p + c}})),
        ));
    }
    pieces.push((0, b"data: [DONE]\n\n".to_vec()));
    Answer {
        status: 200,
        headers: vec![("Content-Type".into(), "text/event-stream".into())],
        body: Body::Pieces(pieces),
        delay_ms: 0,
    }
}

fn anthropic(body: &Value, answer: &str, p: usize, c: usize) -> Answer {
    let model = body["model"].as_str().unwrap_or("");
    if body["stream"] != json!(true) {
        return Answer::json(
            200,
            &json!({"id": "msg_1", "type": "message", "role": "assistant", "model": model,
                    "content": [{"type": "text", "text": answer}], "stop_reason": "end_turn",
                    "usage": {"input_tokens": p, "output_tokens": c}}),
        );
    }
    let mut pieces = vec![(
        0,
        piece(
            &json!({"type": "message_start", "message": {"model": model, "usage": {"input_tokens": p, "output_tokens": 1}}}),
        ),
    )];
    for ch in answer.chars().collect::<Vec<_>>().chunks(8) {
        let text: String = ch.iter().collect();
        pieces.push((
            0,
            piece(&json!({"type": "content_block_delta", "index": 0, "delta": {"type": "text_delta", "text": text}})),
        ));
    }
    pieces.push((
        0,
        piece(&json!({"type": "message_delta", "delta": {"stop_reason": "end_turn"}, "usage": {"output_tokens": c}})),
    ));
    pieces.push((0, piece(&json!({"type": "message_stop"}))));
    Answer {
        status: 200,
        headers: vec![("Content-Type".into(), "text/event-stream".into())],
        body: Body::Pieces(pieces),
        delay_ms: 0,
    }
}

/// The stand-in model. Trouble is asked for in the prompt: [[429]], [[503]], [[503-once]], [[400]], [[401]],
/// [[404model]], [[slowhead]] (3 s before any answer), [[slow]] (0.4 s), [[cut]], [[stall]], [[streamrate]],
/// [[badjson]], [[fixjson]]. Answers say what they were asked: JSON for a schema, citations for passages, MERGED n for
/// a merge of n parts, NOTES i for the map's part i, else ANSWER(model): the prompt's start.
pub fn model_server() -> Script {
    let seen: Arc<Mutex<HashMap<String, usize>>> = Arc::new(Mutex::new(HashMap::new()));
    Arc::new(move |g: &Got| {
        if g.path.ends_with("/api/show") {
            return Answer::json(200, &json!({"parameters": "num_ctx 2048"}));
        }
        let body = g.json();
        let msgs = body["messages"].as_array().cloned().unwrap_or_default();
        let last = msgs
            .iter()
            .rev()
            .find(|m| m["role"] == "user")
            .map(text_of)
            .unwrap_or_default();
        let mut all: Vec<String> = msgs.iter().map(text_of).collect();
        if let Some(sys) = body["system"].as_str() {
            all.insert(0, sys.to_string());
        }
        let all = all.join("\n");
        let model = body["model"].as_str().unwrap_or("").to_string();
        let first_time = |tag: &str| {
            let mut s = seen.lock().unwrap_or_else(|e| e.into_inner());
            let n = s.entry(tag.to_string()).or_insert(0);
            *n += 1;
            *n == 1
        };
        let err = |status: u16, m: &str| Answer::json(status, &json!({"error": {"message": m}}));
        if last.contains("[[429]]") {
            return err(429, "Rate limit reached for requests").header("Retry-After", "7");
        }
        if last.contains("[[503]]") || (last.contains("[[503-once]]") && first_time("503-once")) {
            return err(503, "the server is overloaded");
        }
        if last.contains("[[400]]") {
            return err(400, "bad request: this prompt isn't acceptable");
        }
        if last.contains("[[401]]") {
            return err(401, "Incorrect API key provided");
        }
        if last.contains("[[404model]]") {
            return err(404, "model \"nope\" not found, try pulling it first");
        }
        if last.contains("[[streamrate]]") {
            return Answer {
                status: 200,
                headers: vec![("Content-Type".into(), "text/event-stream".into())],
                body: Body::Pieces(vec![(
                    0,
                    piece(
                        &json!({"error": {"message": "Rate limit reached for requests", "type": "rate_limit_error"}}),
                    ),
                )]),
                delay_ms: 0,
            };
        }
        let answer: String = if all.contains("JSON Schema") {
            if all.contains("[[badjson]]") {
                "this is not json, sorry".into()
            } else if all.contains("[[fixjson]]") && !all.contains("doesn't work") {
                "```json\n{\"title\": 5}\n```".into()
            } else {
                "{\"title\": \"A day in Lahore\", \"people\": 2}".into()
            }
        } else if last.starts_with("Passages:") {
            "Sara is in Lahore [1]. The launch is planned [2][1]. Also [9].".into()
        } else if last.contains("Merge them") {
            format!("MERGED {}", last.matches("Part ").count().max(1))
        } else if let Some(i) = last.find("this part (") {
            let n = last[i + "this part (".len()..]
                .split(' ')
                .next()
                .unwrap_or("?")
                .to_string();
            format!("NOTES {n}")
        } else {
            format!(
                "ANSWER({model}): {}",
                last.chars().take(60).collect::<String>()
            )
        };
        let (p, c) = (all.chars().count() / 4 + 1, answer.chars().count() / 4 + 1);
        if g.path.ends_with("/messages") {
            return anthropic(&body, &answer, p, c);
        }
        let usage = (body["stream_options"]["include_usage"] == json!(true)).then_some((p, c));
        let mut a = sse(&answer, &model, usage);
        if last.contains("[[slowhead]]") {
            a.delay_ms = 3000;
        }
        if last.contains("[[slow]]") {
            a.delay_ms = 400;
        }
        if last.contains("[[cut]]") {
            a.body = Body::Cut(vec![piece(
                &json!({"model": model, "choices": [{"index": 0, "delta": {"content": "Half an ans"}}]}),
            )]);
        }
        if last.contains("[[stall]]") {
            a.body = Body::Stall(
                piece(
                    &json!({"model": model, "choices": [{"index": 0, "delta": {"content": "Wait"}}]}),
                ),
                6000,
            );
        }
        a
    })
}

/// A home with the fixture's catalogue and Settings › AI on the stand-in (an Ollama: no key, its own context).
pub fn home_with_model(
    d: &Dir,
    url: &str,
    extra: &str,
) -> Result<(std::path::PathBuf, Arc<fusion_reads::api::Api>)> {
    let (home, api) = fixture(d)?;
    let cfg = home.join("config.yml");
    let mut text = std::fs::read_to_string(&cfg).map_err(os)?;
    text.push_str(&format!(
        "\nai_provider: ollama\nai_base_url: {url}/v1\nai_model: fake-1\nai_concurrent: 2\nai_timeout: 1\n\
         ai_call_timeout: 3\n{extra}"
    ));
    std::fs::write(&cfg, text).map_err(os)?;
    Ok((home, api))
}

/// The fixture's recording `media_id` as the engine sees it.
pub fn recording(api: &fusion_reads::api::Api, media_id: i64) -> Result<ResourceView> {
    let st = engine::open(&api.db_path())?;
    let rid = fusion_resources::model::for_media(&st, media_id)?;
    CatalogueResources::new(st)
        .views(&[rid])
        .map_err(fail)?
        .into_iter()
        .next()
        .ok_or_else(|| fail("no view"))
}

fn plain(id: i64) -> ResourceView {
    ResourceView {
        id,
        kind: "document".into(),
        name: Some("notes.txt".into()),
        digest: Some(format!("{id:064}")),
        ..ResourceView::default()
    }
}

fn step(kind: &str) -> Result<Arc<dyn Step>> {
    llm::steps()
        .into_iter()
        .find(|s| s.spec().kind == kind)
        .ok_or_else(|| fail(format!("no step {kind}")))
}

fn class_of(
    r: &std::result::Result<fusion_flow::StepOutputs, fusion_flow::StepError>,
) -> FailureClass {
    match r {
        Ok(_) => FailureClass::Cancelled,
        Err(e) => e.class.clone(),
    }
}

fn text_input(t: &str) -> Values {
    Values::from([("text".to_string(), json!(t))])
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn prompts_answer_as_text_and_as_json() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("llm-prompt")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let prompt = step("llm.prompt")?;
    let kept = Kept::default();
    let r = plain(7);

    // text: the answer, how it was made, the tokens as the cost (the stream asked for them)
    let out = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "Say hello about {text}"}),
        text_input("Lahore"),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.values["text"],
        json!("ANSWER(fake-1): Say hello about Lahore")
    );
    assert!(!out.values.contains_key("json"));
    let m = &out.values["model"];
    assert_eq!(
        (
            m["endpoint"].clone(),
            m["provider"].clone(),
            m["model"].clone(),
            m["executor"].clone()
        ),
        (
            json!("main"),
            json!("ollama"),
            json!("fake-1"),
            json!("llm:main/fake-1")
        )
    );
    let tokens = m["tokens"]["prompt"].as_i64().unwrap_or(0)
        + m["tokens"]["completion"].as_i64().unwrap_or(0);
    assert!(tokens > 0, "{m}");
    assert_eq!(out.cost, Some(tokens as f64));
    let sent = fake.requests();
    let chat = sent.last().ok_or_else(|| fail("no request"))?;
    assert_eq!(chat.path, "/v1/chat/completions");
    assert_eq!(
        chat.json()["stream_options"],
        json!({"include_usage": true})
    );
    assert_eq!(chat.json()["model"], json!("fake-1"));

    // the resource's own transcript fills {text} when nothing comes in; a node's own model
    let m1 = recording(&api, 1)?;
    let out = run_step(
        &*prompt,
        &env,
        &m1,
        json!({"prompt": "Lines: {text}", "model": "other-7b"}),
        Values::new(),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let said = out.values["text"].as_str().unwrap_or("");
    assert!(
        said.starts_with("ANSWER(other-7b): Lines: [") && said.contains(']'),
        "{said}"
    );
    let system = fake
        .requests()
        .last()
        .map(|g| g.json()["messages"][0]["content"].clone());
    assert!(
        system
            .as_ref()
            .and_then(Value::as_str)
            .is_some_and(|s| s.contains("transcripts of recorded conversations")),
        "a transcript gets the workflows' system prompt: {system:?}"
    );
    // a prompt that reads {text} on a resource without any fails for good
    let none = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "Lines: {text}"}),
        Values::new(),
        &kept,
    )
    .await;
    assert_eq!(class_of(&none), FailureClass::Permanent);

    // JSON: checked against the schema; mended once; or failed
    let schema = json!({"type": "object", "required": ["title"], "properties": {"title": {"type": "string"}}});
    let out = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "Name it", "output": "json", "schema": schema}),
        Values::new(),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        out.values["json"],
        json!({"title": "A day in Lahore", "people": 2})
    );
    let before = fake.count("/v1/chat");
    let out = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "Name it [[fixjson]]", "output": "json", "schema": schema}),
        Values::new(),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["json"]["title"], json!("A day in Lahore"));
    assert_eq!(fake.count("/v1/chat") - before, 2, "one turn to mend it");
    let mended = fake
        .requests()
        .last()
        .map(|g| g.json()["messages"].as_array().map_or(0, Vec::len));
    assert_eq!(mended, Some(4));
    let bad = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "Name it [[badjson]]", "output": "json", "schema": schema}),
        Values::new(),
        &kept,
    )
    .await;
    match &bad {
        Err(e) => {
            assert_eq!(
                (e.class.clone(), e.kind.as_str()),
                (FailureClass::Permanent, "json shape")
            );
            assert!(e.message.contains("isn't JSON"), "{}", e.message);
        }
        Ok(o) => return Err(fail(format!("a bad shape went through: {:?}", o.values))),
    }
    assert!(
        llm::json_answer("{\"title\": 5}", &schema)
            .is_err_and(|e| e.contains("title must be string"))
    );
    assert_eq!(
        llm::json_answer("Here: [1, 2]", &json!({"type": "array"})),
        Ok(json!([1, 2]))
    );
    // a small model's near misses: names as objects, the list without the object around it, one value for a list
    let tree = json!({"type": "object", "required": ["labels"], "properties": {"labels": {"type": "array", "items": {
        "type": "object", "required": ["label"], "properties": {"label": {"type": "string"},
        "children": {"type": "array", "items": {"type": "string"}}}}}}});
    let want = Ok(json!({"labels": [{"label": "Bees", "children": ["Hives"]}]}));
    for near in [
        r#"{"labels": [{"label": "Bees", "children": [{"label": "Hives", "children": []}]}]}"#,
        r#"[{"label": "Bees", "children": ["Hives"]}]"#,
        r#"{"labels": {"label": "Bees", "children": "Hives"}}"#,
    ] {
        assert_eq!(llm::json_answer(near, &tree), want, "{near}");
    }
    assert_eq!(
        llm::json_answer(
            r#"{"n": "4"}"#,
            &json!({"type": "object", "properties": {"n": {"type": "integer"}}})
        ),
        Ok(json!({"n": 4}))
    );
    // no likely reading: still a failure, with what's wrong as the model wrote it
    assert!(
        llm::json_answer(r#"{"labels": [{"name": "Bees"}]}"#, &tree)
            .is_err_and(|e| e.contains("label"))
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn failures_are_classified() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("llm-failures")?;
    let (home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let prompt = step("llm.prompt")?;
    let kept = Kept::default();
    let r = plain(8);
    let ask = |p: &str| json!({"prompt": p});
    let cases: Vec<(&str, FailureClass, &str)> = vec![
        (
            "[[429]]",
            FailureClass::RateLimited { retry_after_s: 7 },
            "rate limited",
        ),
        (
            "[[streamrate]]",
            FailureClass::RateLimited { retry_after_s: 0 },
            "rate limited",
        ),
        ("[[503]]", FailureClass::Transient, "http 503"),
        ("[[slowhead]]", FailureClass::Transient, "timeout"),
        ("[[cut]]", FailureClass::Transient, "cut off"),
        ("[[stall]]", FailureClass::Transient, "timeout"),
        ("[[400]]", FailureClass::Permanent, "http 400"),
        (
            "[[401]]",
            FailureClass::Blocked {
                needs: "llm:main:key".into(),
            },
            "http 401",
        ),
        (
            "[[404model]]",
            FailureClass::Blocked {
                needs: "llm:main:model".into(),
            },
            "no model",
        ),
    ];
    for (asked, class, kind) in cases {
        let started = std::time::Instant::now();
        let got = run_step(
            &*prompt,
            &env,
            &r,
            ask(&format!("Go {asked}")),
            Values::new(),
            &kept,
        )
        .await;
        match got {
            Err(e) => assert_eq!(
                (e.class, e.kind.as_str()),
                (class, kind),
                "{asked}: {}",
                e.message
            ),
            Ok(o) => return Err(fail(format!("{asked} went through: {:?}", o.values))),
        }
        assert!(
            started.elapsed().as_secs_f64() < 5.5,
            "{asked} took {:?}",
            started.elapsed()
        );
    }
    // a refused connection (the server isn't running) blocks the node on `<server>:down`, in plain words
    let gone = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "hi", "provider": "custom", "base_url": "http://127.0.0.1:9/v1", "model": "m"}),
        Values::new(),
        &kept,
    )
    .await;
    match &gone {
        Err(e) => {
            assert_eq!(
                (e.class.clone(), e.kind.as_str()),
                (
                    FailureClass::Blocked {
                        needs: "llm:custom@127.0.0.1:9:down".into()
                    },
                    "down"
                )
            );
            assert_eq!(
                e.message,
                "llm:custom@127.0.0.1:9 isn't answering. These items wait and go on by themselves once it answers."
            );
            assert!(
                e.detail.contains("can't reach http://127.0.0.1:9/v1"),
                "{}",
                e.detail
            );
        }
        Ok(_) => return Err(fail("a refused connection went through")),
    }
    // a connection made and then cut off, or a server that answers 503, is still transient (above); so is the
    // mapping of a lost connection on its own
    let lost = fusion_reads::llm::LlmError {
        message: "the answer was cut off (connection reset)".into(),
        retryable: true,
        ..Default::default()
    };
    assert_eq!(
        llm::llm_failure(&lost, "llm:main").class,
        FailureClass::Transient
    );
    let refused = fusion_reads::llm::LlmError {
        message: "can't reach http://localhost:11434/v1: io: Connection refused".into(),
        retryable: true,
        unreachable: true,
        ..Default::default()
    };
    assert_eq!(
        llm::llm_failure(&refused, "llm:main").class,
        FailureClass::Blocked {
            needs: "llm:main:down".into()
        }
    );
    // what's missing blocks the node on it: a model, an endpoint, a key
    reconfigure(&home, "ai_model: fake-1", "ai_model: \"\"")?;
    let no_model = run_step(&*prompt, &env, &r, ask("hi"), Values::new(), &kept).await;
    match &no_model {
        Err(e) => {
            assert_eq!(
                e.class,
                FailureClass::Blocked {
                    needs: "llm:main:model".into()
                }
            );
            assert!(
                e.message.contains("ai_model isn't set") && e.message.contains("Settings › AI"),
                "{}",
                e.message
            );
        }
        Ok(_) => return Err(fail("no model went through")),
    }
    reconfigure(&home, "ai_model: \"\"", "ai_model: fake-1")?;
    let no_endpoint = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "hi", "endpoint": "nope"}),
        Values::new(),
        &kept,
    )
    .await;
    assert_eq!(
        class_of(&no_endpoint),
        FailureClass::Blocked {
            needs: "llm:nope".into()
        }
    );
    let keyless = std::env::var("PYTTS_AI_API_KEY").is_err()
        && std::env::var("OPENAI_API_KEY").is_err()
        && std::env::var("FUSION_AI_API_KEY").is_err();
    if keyless {
        let no_key = run_step(
            &*prompt,
            &env,
            &r,
            json!({"prompt": "hi", "provider": "openai", "base_url": format!("{}/v1", fake.url), "model": "m"}),
            Values::new(),
            &kept,
        )
        .await;
        let needs = format!("llm:openai@127.0.0.1:{}:key", fake.port);
        assert_eq!(class_of(&no_key), FailureClass::Blocked { needs });
    }
    // the mapping on its own: Retry-After rounds up; "cancelled" is the gate giving up a cancelled wait
    let e = fusion_reads::llm::LlmError {
        message: "x is rate-limiting (429)".into(),
        status: 429,
        retry_after: Some(2.2),
        retryable: true,
        ..Default::default()
    };
    assert_eq!(
        llm::llm_failure(&e, "llm:main").class,
        FailureClass::RateLimited { retry_after_s: 3 }
    );
    // Fusion's own model while it's fetched or loaded: looked at again soon, and no try is used up
    let e = fusion_reads::llm::LlmError {
        message: format!(
            "fusion is busy (503): it is getting ready; {}",
            fusion_reads::llm::COMES_BY_ITSELF
        ),
        status: 503,
        retry_after: Some(20.0),
        retryable: true,
        ..Default::default()
    };
    assert_eq!(
        llm::llm_failure(&e, "llm:main").class,
        FailureClass::Pending { retry_after_s: 5 }
    );
    let e = fusion_reads::llm::LlmError::new("cancelled");
    assert_eq!(
        llm::llm_failure(&e, "llm:main").class,
        FailureClass::Cancelled
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_gate_lets_no_more_through_than_ai_concurrent() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("llm-gate")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let prompt = step("llm.prompt")?;
    let r = plain(9);
    let one = |n: usize| {
        let (prompt, env, r) = (prompt.clone(), &env, &r);
        async move {
            let kept = Kept::default();
            run_step(
                &*prompt,
                env,
                r,
                json!({"prompt": format!("call {n} [[slow]]")}),
                Values::new(),
                &kept,
            )
            .await
        }
    };
    let started = std::time::Instant::now();
    let (a, b, c, dd, e) = tokio::join!(one(1), one(2), one(3), one(4), one(5));
    for got in [a, b, c, dd, e] {
        got.map_err(|e| fail(e.to_string()))?;
    }
    // five asked at once, 0.4 s each: two at a time (ai_concurrent: 2), so three rounds
    assert_eq!(fake.most.load(Ordering::SeqCst), 2);
    assert!(
        started.elapsed().as_secs_f64() >= 1.15,
        "{:?}",
        started.elapsed()
    );
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn map_and_reduce_as_the_workflows_do() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("llm-map")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let map = step("llm.map")?;
    let reduce = step("llm.reduce")?;
    let r = plain(10);
    // 60 lines of 100 characters: more than an Ollama with num_ctx 2048 takes at once (its /api/show says)
    let lines: Vec<String> = (0..60)
        .map(|i| {
            format!(
                "[00:{:02}:{:02}] Sara: line {i:02} {}",
                i / 60,
                i % 60,
                "x".repeat(70)
            )
        })
        .collect();
    let text = lines.join("\n");
    let kept = Kept::default();
    let out = run_step(&*map, &env, &r, json!({}), text_input(&text), &kept)
        .await
        .map_err(|e| fail(e.to_string()))?;
    let parts = out.values["parts"].as_array().cloned().unwrap_or_default();
    let budget = (2048.0 * 3.5 * 0.55) as i64;
    let chunks = fusion_reads::ai::chunk_lines(&lines, budget, 2);
    assert!(chunks.len() >= 2, "{}", chunks.len());
    assert_eq!(parts.len(), chunks.len());
    assert_eq!(parts[0], json!("NOTES 1"));
    assert!(
        out.values["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("Part 1 of "))
    );
    assert!(
        fake.count("/api/show") >= 1,
        "the server's own context was asked"
    );
    assert!(out.cost.is_some_and(|c| c > 0.0));
    let saved = kept
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default();
    assert_eq!(saved["parts"].as_array().map(Vec::len), Some(chunks.len()));

    // stopped at a part that failed (503, once): the parts before it are kept, and the retry goes on from there
    let mut lines2 = lines.clone();
    lines2[50] = format!("[00:00:50] Sara: [[503-once]] {}", "y".repeat(60));
    let kept2 = Kept::default();
    fake.clear();
    let first = run_step(
        &*map,
        &env,
        &r,
        json!({}),
        text_input(&lines2.join("\n")),
        &kept2,
    )
    .await;
    assert_eq!(class_of(&first), FailureClass::Transient);
    let done_before = kept2
        .0
        .lock()
        .unwrap_or_else(|e| e.into_inner())
        .clone()
        .unwrap_or_default()["parts"]
        .as_array()
        .map_or(0, Vec::len);
    assert!(done_before >= 1, "the parts before the failure are kept");
    let calls_before = fake.count("/v1/chat");
    let again = run_step(
        &*map,
        &env,
        &r,
        json!({}),
        text_input(&lines2.join("\n")),
        &kept2,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        again.values["parts"].as_array().map(Vec::len),
        Some(chunks.len())
    );
    assert_eq!(
        fake.count("/v1/chat") - calls_before,
        chunks.len() - done_before,
        "only the parts not done yet are asked again"
    );

    // reduce: one call when the parts fit; in rounds when they don't
    let out = run_step(
        &*reduce,
        &env,
        &r,
        json!({}),
        Values::from([(
            "parts".to_string(),
            json!(["first notes", "second notes", "third notes"]),
        )]),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["text"], json!("MERGED 3"));
    fake.clear();
    let long: Vec<Value> = (0..6)
        .map(|i| json!(format!("{i} {}", "z".repeat(1500))))
        .collect();
    let out = run_step(
        &*reduce,
        &env,
        &r,
        json!({}),
        Values::from([("parts".to_string(), json!(long))]),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert!(
        out.values["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("MERGED"))
    );
    assert!(fake.count("/v1/chat") > 1, "merged in rounds");
    let nothing = run_step(
        &*reduce,
        &env,
        &r,
        json!({}),
        Values::from([("parts".to_string(), json!([]))]),
        &kept,
    )
    .await;
    assert_eq!(class_of(&nothing), FailureClass::Permanent);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn answers_cite_their_passages() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("llm-ask")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let ask = step("llm.ask")?;
    let kept = Kept::default();
    let r = plain(11);
    let passages = json!([
        {"text": "Sara is in Lahore for the week.", "resource": 12, "ref": "x12", "title": "Trip notes", "page": 3},
        "The launch is planned for May."
    ]);
    let out = run_step(
        &*ask,
        &env,
        &r,
        json!({"question": "Where is Sara?"}),
        Values::from([("passages".to_string(), passages)]),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let a = &out.values["answer"];
    assert_eq!(
        a["text"],
        json!("Sara is in Lahore [1]. The launch is planned [2][1]. Also [9].")
    );
    assert_eq!(a["citations"].as_array().map(Vec::len), Some(2));
    assert_eq!(
        (
            a["citations"][0]["n"].clone(),
            a["citations"][0]["resource"].clone(),
            a["citations"][0]["page"].clone()
        ),
        (json!(1), json!(12), json!(3))
    );
    assert_eq!(a["unknown"], json!([9]));
    let sent = fake
        .requests()
        .last()
        .map(|g| text_of(&g.json()["messages"][1]))
        .unwrap_or_default();
    assert!(
        sent.contains("[1] (Trip notes · page 3)\nSara is in Lahore"),
        "{sent}"
    );
    assert!(sent.ends_with("Question: Where is Sara?"), "{sent}");
    // from the recording's own transcript: passages at their lines' times
    let m1 = recording(&api, 1)?;
    let out = run_step(
        &*ask,
        &env,
        &m1,
        json!({"question": "What happens?"}),
        Values::new(),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let c = &out.values["answer"]["citations"][0];
    assert_eq!(c["ref"], json!("m1"));
    assert!(c["t0"].as_f64().is_some(), "{c}");
    let none = run_step(&*ask, &env, &m1, json!({}), Values::new(), &kept).await;
    assert_eq!(class_of(&none), FailureClass::Permanent, "no question");
    // the pieces
    assert_eq!(llm::citations("a [2] b [1, 3] c [x] [2]"), vec![2, 1, 3]);
    let ps = llm::passages_of(&json!({"passages": ["one apple", {"content": "two pears"}, ""]}));
    assert_eq!(ps.len(), 2);
    let many: Vec<llm::Passage> = (0..10)
        .map(|i| llm::Passage {
            text: if i == 7 {
                "the launch in Lahore".into()
            } else {
                format!("nothing {i}")
            },
            ..llm::Passage::default()
        })
        .collect();
    assert_eq!(llm::pick(&many, "When is the launch?", 60, 40), vec![7]);
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn endpoints_lanes_and_memo_extras() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("llm-endpoints")?;
    let (home, api) = home_with_model(&d, &fake.url, "")?;
    let env: StepEnv = env_for(&api, &d);
    let prompt = step("llm.prompt")?;
    let kept = Kept::default();
    let r = plain(12);

    // Settings › Ask › Models' endpoints, their keys kept there: an OpenAI-compatible one and an Anthropic one
    std::fs::write(
        home.join("ask.json"),
        json!({"models": {"endpoints": [
            {"id": "e1", "label": "Box", "provider": "custom", "base_url": format!("{}/v1", fake.url), "model": "fake-2"},
            {"id": "e2", "label": "Claude", "provider": "anthropic", "base_url": format!("{}/v1", fake.url), "model": "claude-x"}
        ]}})
        .to_string(),
    )
    .map_err(os)?;
    std::fs::write(
        home.join("ask-secrets.json"),
        json!({"endpoint_keys": {"e1": "key-one", "e2": "key-two"}}).to_string(),
    )
    .map_err(os)?;
    let out = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "hi", "endpoint": "e1"}),
        Values::new(),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert_eq!(out.values["text"], json!("ANSWER(fake-2): hi"));
    assert_eq!(out.values["model"]["executor"], json!("llm:e1/fake-2"));
    let g = fake.requests().last().cloned().unwrap_or_default();
    assert_eq!(g.header("authorization"), Some("Bearer key-one"));
    let out = run_step(
        &*prompt,
        &env,
        &r,
        json!({"prompt": "hi", "endpoint": "e2"}),
        Values::new(),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    let g = fake.requests().last().cloned().unwrap_or_default();
    assert_eq!(
        (g.path.as_str(), g.header("x-api-key")),
        ("/v1/messages", Some("key-two"))
    );
    assert!(
        out.values["text"]
            .as_str()
            .is_some_and(|t| t.starts_with("ANSWER(claude-x)"))
    );
    assert!(
        out.cost.is_some_and(|c| c > 0.0),
        "Anthropic's usage counted"
    );
    // its streamed answers count too (the map streams)
    let map = step("llm.map")?;
    let out = run_step(
        &*map,
        &env,
        &r,
        json!({"endpoint": "e2"}),
        text_input("[00:00:01] A: hello"),
        &kept,
    )
    .await
    .map_err(|e| fail(e.to_string()))?;
    assert!(
        out.cost.is_some_and(|c| c > 0.0),
        "{:?}",
        out.values["model"]
    );

    // lanes: one per server
    assert_eq!(prompt.lane(&json!({})), "remote:llm:main");
    assert_eq!(prompt.lane(&json!({"endpoint": "main"})), "remote:llm:main");
    assert_eq!(prompt.lane(&json!({"endpoint": "e1"})), "remote:llm:e1");
    assert_eq!(
        prompt.lane(&json!({"provider": "ollama"})),
        "remote:llm:ollama"
    );
    assert_eq!(
        prompt.lane(&json!({"provider": "ollama", "base_url": "http://GPU-box:11434/v1"})),
        "remote:llm:ollama@gpu-box:11434"
    );
    assert_eq!(prompt.spec().lane(), "remote:llm:main");
    for s in llm::steps() {
        assert!(s.spec().memo, "{} is memoized", s.spec().kind);
        assert_eq!(s.spec().class, fusion_flow::Class::Remote);
    }

    // memo extras: the model as the settings pick it, and the text read off the resource
    let m1 = recording(&api, 1)?;
    let params = fusion_flow::params::with_defaults(&prompt.spec().params, &json!({"prompt": "x"}));
    let first = prompt.memo_extra(&params, &m1, &Values::new(), &env);
    assert_eq!(
        first.as_ref().map(|e| e["model"]["model"].clone()),
        Some(json!("fake-1"))
    );
    assert!(
        first
            .as_ref()
            .is_some_and(|e| e["text"].as_str().is_some_and(|t| t.starts_with("sha256:")))
    );
    let fed = prompt.memo_extra(&params, &m1, &text_input("given"), &env);
    assert!(
        fed.as_ref().is_some_and(|e| e.get("text").is_none()),
        "a text that came in is in the key already"
    );
    reconfigure(&home, "ai_model: fake-1", "ai_model: fake-9")?;
    let other_model = prompt.memo_extra(&params, &m1, &Values::new(), &env);
    assert_ne!(first, other_model);
    assert_eq!(
        other_model.as_ref().map(|e| e["model"]["model"].clone()),
        Some(json!("fake-9"))
    );
    {
        let st = api.store()?;
        fusion_reads::db::exec(
            &st,
            "UPDATE segments SET text = text || ' (edited)' WHERE media_id = 1 AND idx = \
             (SELECT MIN(idx) FROM segments WHERE media_id = 1)",
            &[],
        )?;
        fusion_reads::db::commit(&st)?;
    }
    let edited = prompt.memo_extra(&params, &m1, &Values::new(), &env);
    assert_ne!(
        other_model.as_ref().map(|e| e["text"].clone()),
        edited.as_ref().map(|e| e["text"].clone()),
        "an edited transcript is new work"
    );
    Ok(())
}
