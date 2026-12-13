//! The AI agent (`agent.run`) and the judge (`llm.judge`) against a stand-in model: the agent reads the resource's
//! folder with the tools it was given (and only those), answers in the shape asked for (mended once when it isn't),
//! keeps its items as results and its metadata as facts when asked; its limits (turns, tokens) make it answer early, a
//! small context makes the conversation compact; the judge scores each item and sends the doubtful ones on `low`.

use std::sync::Arc;

use fusion_flow::ResourceView;
use fusion_flow::step::{Step, Values};
use serde_json::{Value, json};

use super::fake::{Answer, Body, Fake, Got, Script};
use super::llm::home_with_model;
use super::{Kept, dir, env_for, fail, model_turn, os, run_step};
use fusion_config::Result;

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

/// A streamed answer: text, or one tool call; usage last.
fn streamed(text: &str, call: Option<(&str, Value)>, usage: (usize, usize)) -> Answer {
    let mut pieces = Vec::new();
    if !text.is_empty() {
        pieces.push((
            0,
            piece(&json!({"choices": [{"index": 0, "delta": {"content": text}}]})),
        ));
    }
    let finish = match call {
        Some((name, args)) => {
            pieces.push((0, piece(&json!({"choices": [{"index": 0, "delta": {"tool_calls": [{"index": 0,
                "id": "call_1", "type": "function", "function": {"name": name, "arguments": args.to_string()}}]}}]}))));
            "tool_calls"
        }
        None => "stop",
    };
    pieces.push((
        0,
        piece(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": finish}]})),
    ));
    pieces.push((0, piece(&json!({"choices": [], "usage": {"prompt_tokens": usage.0, "completion_tokens": usage.1}}))));
    pieces.push((0, b"data: [DONE]\n\n".to_vec()));
    Answer {
        status: 200,
        headers: vec![("Content-Type".into(), "text/event-stream".into())],
        body: Body::Pieces(pieces),
        delay_ms: 0,
    }
}

/// The agent's answer when it is done.
pub const AGENT_ANSWER: &str = r#"{"summary": "An invoice.", "tags": ["invoice", "2024"], "items": [{"label": "Ali Raza", "type": "Person", "confidence": 0.95}], "metadata": {"vendor": "Ali Raza", "year": 2024}, "confidence": 0.9}"#;

/// The stand-in for the agent and the judge (and the entities' prompt). The agent: with tools and no tool result yet,
/// a call to the tool its objective names in `[[tool:<name> <json args>]]` (else `read_file notes.txt`), or another
/// call every time with `[[always-tools]]`; then its answer ([`AGENT_ANSWER`]; not JSON first with `[[mend]]`). A
/// summary asked for: SUMMARY. The judge: each item 0.8. The entities' prompt: Ali and Lahore.
pub fn agent_server() -> Script {
    Arc::new(move |g: &Got| {
        if g.path.ends_with("/api/show") {
            return Answer::json(200, &json!({"parameters": "num_ctx 32768"}));
        }
        let body = g.json();
        let msgs = body["messages"].as_array().cloned().unwrap_or_default();
        let all: String = msgs.iter().map(text_of).collect::<Vec<_>>().join("\n");
        let tooled = msgs.iter().any(|m| m["role"] == "tool");
        let has_tools = body["tools"].as_array().is_some_and(|t| !t.is_empty());
        let usage = (all.chars().count() / 4 + 1, 20);
        if all.contains("You summarise a conversation") {
            return streamed("SUMMARY of the work so far.", None, usage);
        }
        if all.contains("Score each item") {
            let items = all
                .split("Items:\n")
                .nth(1)
                .and_then(|r| r.split("\n\nEvidence").next())
                .map_or(0, |l| l.lines().filter(|l| !l.trim().is_empty()).count());
            let scores: Vec<Value> = (1..=items)
                .map(|n| json!({"n": n, "confidence": 0.8, "reason": "said once"}))
                .collect();
            return streamed(&Value::Array(scores).to_string(), None, usage);
        }
        if all.contains("List the people") {
            return streamed(
                r#"{"entities": [{"label": "Ali", "type": "Person"}, {"label": "Lahore", "type": "Location"}]}"#,
                None,
                usage,
            );
        }
        if has_tools && (!tooled || all.contains("[[always-tools]]")) {
            let (name, args) = match all
                .split("[[tool:")
                .nth(1)
                .and_then(|r| r.split("]]").next())
            {
                Some(spec) => {
                    let (n, a) = spec.split_once(' ').unwrap_or((spec, "{}"));
                    (n.to_string(), serde_json::from_str(a).unwrap_or(json!({})))
                }
                None => ("read_file".to_string(), json!({"path": "notes.txt"})),
            };
            return streamed("Looking.", Some((&name, args)), usage);
        }
        if all.contains("[[mend]]") && !all.contains("doesn't work") {
            return streamed("Here is what I found: an invoice.", None, usage);
        }
        streamed(AGENT_ANSWER, None, usage)
    })
}

fn doc(id: i64, path: &std::path::Path) -> ResourceView {
    ResourceView {
        id,
        kind: "document".into(),
        name: Some("notes.txt".into()),
        path: Some(path.to_string_lossy().into_owned()),
        digest: Some(format!("{id:064}")),
        ..ResourceView::default()
    }
}

fn step(kind: &str) -> Result<Arc<dyn Step>> {
    crate::steps()
        .into_iter()
        .find(|s| s.spec().kind == kind)
        .ok_or_else(|| fail(format!("no step {kind}")))
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_agent_works_with_its_tools_and_answers_in_shape() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(agent_server());
    let d = dir("agent-run")?;
    let (_home, api) = home_with_model(&d, &fake.url, "ai_context_tokens: 32000\n")?;
    let env = env_for(&api, &d);
    let docs = d.0.join("docs");
    std::fs::create_dir_all(&docs).map_err(os)?;
    let file = docs.join("notes.txt");
    std::fs::write(
        &file,
        "Invoice 2024-17 from Ali Raza, Lahore. Total 12,000 PKR.\n",
    )
    .map_err(os)?;
    let agent = step("agent.run")?;
    let r = doc(11, &file);

    // the files tools only: it reads the file, answers in shape; items as results, metadata as facts
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Tag this file and say who sent it.", "tools": ["files"], "facts": true}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    let v = &out.values;
    assert_eq!(v["tags"], json!(["invoice", "2024"]), "{v:?}");
    assert_eq!(v["items"][0]["label"], "Ali Raza");
    assert_eq!(v["confidence"], json!(0.9));
    assert_eq!(v["json"]["metadata"]["vendor"], "Ali Raza");
    let run = &v["run"];
    assert_eq!(run["turns"], 1, "{run}");
    let tools: Vec<&str> = run["tools"]
        .as_array()
        .map(|a| a.iter().filter_map(Value::as_str).collect())
        .unwrap_or_default();
    assert!(
        tools.contains(&"read_file")
            && !tools.contains(&"bash")
            && !tools.contains(&"search_words"),
        "{tools:?}"
    );
    assert!(out.cost.is_some_and(|c| c > 0.0));
    assert_eq!(out.derivatives.len(), 1);
    assert_eq!(out.derivatives[0].kind, "agent");
    assert_eq!(out.texts[0].text, "Ali Raza");
    assert_eq!(
        out.facts[0].data,
        json!({"vendor": "Ali Raza", "year": 2024})
    );
    // the tool's result went back to the model; the model saw only the tools it was given
    let got = fake.requests();
    let chats: Vec<Value> = got
        .iter()
        .filter(|g| g.path.ends_with("/chat/completions"))
        .map(Got::json)
        .collect();
    let second = chats.get(1).ok_or_else(|| fail("no second call"))?;
    assert!(
        second["messages"].as_array().is_some_and(|m| m
            .iter()
            .any(|m| m["role"] == "tool" && text_of(m).contains("Ali Raza"))),
        "{second}"
    );
    let offered: Vec<String> = chats[0]["tools"]
        .as_array()
        .map(|a| {
            a.iter()
                .filter_map(|t| t["function"]["name"].as_str().map(str::to_string))
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        offered,
        ["search_files", "read_file", "list_folder", "run_command"]
    );

    // a tool it wasn't given is refused (the model asks for search_words with only the files tools)
    fake.clear();
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Look it up [[tool:search_words {\"query\": \"Ali\"}]]", "tools": ["files"]}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    let second = fake
        .requests()
        .iter()
        .filter(|g| g.path.ends_with("/chat/completions"))
        .nth(1)
        .map(Got::json)
        .unwrap_or_default();
    assert!(
        second["messages"].as_array().is_some_and(|m| m
            .iter()
            .any(|m| m["role"] == "tool" && text_of(m).contains("isn't one of the tools"))),
        "{second}"
    );
    assert_eq!(out.values["tags"][0], "invoice");

    // an answer not in shape is mended once
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Tag it [[mend]]", "tools": ["files"], "results": false}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(out.values["confidence"], json!(0.9));
    assert!(out.derivatives.is_empty() && out.facts.is_empty());

    // limits: one turn, then it must answer (the finish prompt names what ran out); a token budget does the same
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Keep looking [[always-tools]]", "tools": ["files"], "max_turns": 1}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(
        out.values["run"]["ran_out"], "all 1 steps",
        "{:?}",
        out.values["run"]
    );
    assert_eq!(out.values["run"]["turns"], 1);
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Keep looking [[always-tools]]", "tools": ["files"], "max_tokens": 10}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(
        out.values["run"]["ran_out"], "its 10 tokens",
        "{:?}",
        out.values["run"]
    );

    // a small context: the conversation compacts (the stand-in's summary) and goes on
    std::fs::write(&file, "Invoice from Ali Raza. ".repeat(200)).map_err(os)?;
    fake.clear();
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Tag it.", "tools": ["files"], "context_tokens": 1000, "compact_at": 50, "text_chars": 0}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert!(
        out.values["run"]["compactions"]
            .as_u64()
            .is_some_and(|c| c >= 1),
        "{:?}",
        out.values["run"]
    );
    assert!(fake.requests().iter().any(|g| {
        g.json()["messages"]
            .to_string()
            .contains("SUMMARY of the work")
    }));
    // compaction off: none
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Tag it.", "tools": ["files"], "context_tokens": 1000, "compact_at": 0, "text_chars": 0}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(out.values["run"]["compactions"], 0);

    // the shell picked in a build without a sandbox: said, and the run goes on without it
    let out = run_step(
        &*agent,
        &env,
        &r,
        json!({"objective": "Tag it.", "tools": ["files", "shell"]}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    if fusion_ask::sandbox::default_exec().is_none() {
        assert!(
            out.values["run"]["not_available"]
                .to_string()
                .contains("shell"),
            "{:?}",
            out.values["run"]
        );
    }
    Ok(())
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn the_judge_scores_and_splits() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(agent_server());
    let d = dir("llm-judge")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let judge = step("llm.judge")?;
    let r = doc(12, &d.0.join("none.txt"));
    let items = json!({"entities": [{"label": "Ali", "type": "Person"}, {"label": "Lahore", "type": "Location"}, "Karachi"]});
    let given = Values::from([
        ("items".to_string(), items),
        (
            "text".to_string(),
            json!("Ali went to Lahore, not Karachi."),
        ),
    ]);
    // 0.8 each: all pass at 0.7, so `low` carries nothing
    let out = run_step(
        &*judge,
        &env,
        &r,
        json!({}),
        given.clone(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    let v = &out.values;
    assert_eq!(v["items"].as_array().map(Vec::len), Some(3));
    assert_eq!(
        v["items"][2],
        json!({"label": "Karachi", "confidence": 0.8, "reason": "said once"})
    );
    assert!(v["low"].is_null());
    assert_eq!(v["verdict"]["low_count"], 0);
    assert!(out.cost.is_some());
    // all doubtful at 0.9
    let out = run_step(
        &*judge,
        &env,
        &r,
        json!({"threshold": 0.9}),
        given,
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert_eq!(out.values["low"].as_array().map(Vec::len), Some(3));
    assert_eq!(out.values["verdict"]["low_count"], 3);
    assert_eq!(out.values["verdict"]["min_confidence"], 0.8);
    // nothing to judge: no call
    fake.clear();
    let out = run_step(
        &*judge,
        &env,
        &r,
        json!({}),
        Values::from([("items".to_string(), json!([]))]),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(format!("{e:?}")))?;
    assert!(out.values["low"].is_null());
    assert_eq!(fake.count("/v1/chat"), 0);
    Ok(())
}
