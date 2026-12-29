//! The executors end to end, through a runner of their own (the flows API's e2e has the process's) on a copy of the
//! fixture: a flow that prompts a model about a recording's transcript and posts the answer to a stand-in webhook.
//! Run again, the prompt's answer comes from the memo and the request is made again (it acts); after the settings'
//! model changes, and after the transcript is edited, the prompt runs again. The run's cost is the tokens the model
//! said it used; a budget spent blocks what's left; each server is a lane of its own; an address flows.json doesn't
//! allow is refused. A model server that isn't running yet: the run's items wait for it (blocked on
//! `llm:main:down`), and go on by themselves once it answers.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_flow::{
    FailureClass, Flow, ItemFilter, ItemInfo, RunId, RunOptions, Runner, RunnerConfig, Scope,
};
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueOutputs, CatalogueResources};
use serde_json::{Value, json};

use super::fake::{Answer, Fake, Got, free_port};
use super::llm::{home_with_model, model_server};
use super::{AppHost, dir, fail, model_turn_blocking, os, reconfigure};
use crate::{App, settings};

fn wait_for(
    runner: &Runner,
    run: &RunId,
    what: &str,
    f: impl Fn(&str, &[ItemInfo]) -> bool,
) -> Result<()> {
    let end = Instant::now() + Duration::from_secs(30);
    while Instant::now() < end {
        let state = runner.run_info(run).map(|i| i.state).unwrap_or_default();
        let items = runner
            .items(run, &ItemFilter::default(), None, 100)
            .unwrap_or_default();
        if f(&state, &items) {
            return Ok(());
        }
        std::thread::sleep(Duration::from_millis(30));
    }
    let items = runner
        .items(run, &ItemFilter::default(), None, 100)
        .unwrap_or_default();
    Err(fail(format!("timed out waiting for {what}: {items:?}")))
}

fn item<'a>(items: &'a [ItemInfo], node: &str) -> Option<&'a ItemInfo> {
    items.iter().find(|i| i.node == node)
}

fn state_of(items: &[ItemInfo], node: &str) -> String {
    item(items, node)
        .map(|i| i.state.clone())
        .unwrap_or_default()
}

fn flow(v: Value) -> Result<Flow> {
    Flow::from_json(&v.to_string()).map_err(|p| fail(format!("{p:?}")))
}

#[test]
fn a_recording_prompted_and_its_answer_posted() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(model_server());
    let hook = Fake::start(Arc::new(|g: &Got| {
        Answer::json(200, &json!({"got": g.json()}))
    }));
    let d = dir("executors")?;
    let (home, api) = home_with_model(&d, &model.url, "")?;
    std::fs::write(
        home.join("flows.json"),
        json!({"http_allow": [format!("127.0.0.1:{}", hook.port)], "classes": {"remote": {"llm:main": 2}}})
            .to_string(),
    )
    .map_err(os)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let st = engine::open(&api.db_path())?;
    let store = Arc::new(CatalogueOutputs::new(
        st.clone(),
        DerivedStore::for_home(&home, &api.env),
        settings::made_store(&home, &api.env),
    ));
    let resources = Arc::new(CatalogueResources::new(st.clone()));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store,
        resources,
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.lanes = settings::load(&home).classes;
    cfg.commit_ms = 20;
    let host = Arc::new(AppHost(App::bare(api.clone())));
    let runner = Runner::start(
        cfg,
        crate::catalog().map_err(|p| fail(format!("{p:?}")))?,
        host,
    )
    .map_err(fail)?;
    runner
        .put_flow(flow(json!({
            "format": 1, "id": "summarise", "title": "Summarise and send", "triggers": ["manual"],
            "nodes": [
                {"id": "ask", "step": "llm.prompt", "params": {"prompt": "Summarise this recording in one line: {text}"}},
                {"id": "send", "step": "http.request", "params": {
                    "method": "POST", "url": format!("{}/hook", hook.url),
                    "body": {"summary": "{input}", "from": "{resource.ref}"}}}
            ],
            "edges": [{"from": "ask.text", "to": "send.input"}]
        }))?)
        .map_err(|p| fail(format!("{p:?}")))?;
    let m1 = fusion_resources::model::for_media(&st, 1)?;
    let m2 = fusion_resources::model::for_media(&st, 2)?;
    let start = |flow: &str, ids: Vec<i64>| {
        runner
            .start_run(flow, Scope::Ids { ids }, RunOptions::default())
            .map_err(|p| fail(format!("{p:?}")))
    };
    let both_done = |s: &str, items: &[ItemInfo]| s == "done" && items.len() == 2;

    // the recording prompted about, its answer posted
    let run = start("summarise", vec![m1])?;
    wait_for(&runner, &run, "the first run", both_done)?;
    let items = runner
        .items(&run, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (state_of(&items, "ask"), state_of(&items, "send")),
        ("done".into(), "done".into()),
        "{items:?}"
    );
    assert_eq!(
        item(&items, "ask").map(|i| i.lane.as_str()),
        Some("remote:llm:main")
    );
    let http_lane = format!("remote:http:127.0.0.1:{}", hook.port);
    assert_eq!(
        item(&items, "send").map(|i| i.lane.clone()),
        Some(http_lane)
    );
    let posted = hook.requests();
    assert_eq!(posted.len(), 1);
    let first_key = posted[0]
        .header("idempotency-key")
        .unwrap_or("")
        .to_string();
    assert_eq!(first_key.len(), 32, "the post carries the item's key");
    let body = posted[0].json();
    assert_eq!(body["from"], json!("m1"));
    let summary = body["summary"].as_str().unwrap_or("").to_string();
    assert!(
        summary.starts_with("ANSWER(fake-1): Summarise this recording in one line: ["),
        "{summary}"
    );
    let info = runner.run_info(&run).map_err(|e| fail(e.to_string()))?;
    assert!(
        info.spent > 0.0,
        "the tokens are the run's cost: {}",
        info.spent
    );
    let memo = {
        let s = api.store()?;
        fusion_reads::db::scalar(
            &s,
            "SELECT outputs FROM flow_memo WHERE step = 'llm.prompt'",
            &[],
        )?
        .to_str()
    };
    assert!(memo.contains(&summary.replace('"', "\\\"")), "{memo}");
    let asked = model.count("/v1/chat");

    // again: the answer from the memo; the request made again (it acts, so it isn't memoized)
    let run2 = start("summarise", vec![m1])?;
    wait_for(&runner, &run2, "the second run", both_done)?;
    let items = runner
        .items(&run2, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (state_of(&items, "ask"), state_of(&items, "send")),
        ("cached".into(), "done".into())
    );
    assert_eq!(model.count("/v1/chat"), asked);
    assert_eq!(hook.requests().len(), 2);
    let second_key = hook.requests()[1]
        .header("idempotency-key")
        .unwrap_or("")
        .to_string();
    assert!(
        second_key.len() == 32 && second_key != first_key,
        "another run is another send: {first_key} {second_key}"
    );
    assert_eq!(
        runner.run_info(&run2).map(|i| i.spent).unwrap_or(-1.0),
        0.0,
        "a memo hit costs nothing"
    );

    // the settings' model changed: new work
    reconfigure(&home, "ai_model: fake-1", "ai_model: fake-3")?;
    let run3 = start("summarise", vec![m1])?;
    wait_for(&runner, &run3, "the run on another model", both_done)?;
    let items = runner
        .items(&run3, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(state_of(&items, "ask"), "done");
    assert_eq!(
        model.requests().last().map(|g| g.json()["model"].clone()),
        Some(json!("fake-3"))
    );

    // the transcript edited: new work
    {
        let s = api.store()?;
        fusion_reads::db::exec(
            &s,
            "UPDATE segments SET text = text || ' (edited)' WHERE media_id = 1 AND idx = \
             (SELECT MIN(idx) FROM segments WHERE media_id = 1)",
            &[],
        )?;
        fusion_reads::db::commit(&s)?;
    }
    let run4 = start("summarise", vec![m1])?;
    wait_for(
        &runner,
        &run4,
        "the run on the edited transcript",
        both_done,
    )?;
    let items = runner
        .items(&run4, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(state_of(&items, "ask"), "done");
    let last = model
        .requests()
        .last()
        .map(|g| g.json()["messages"][1]["content"].clone());
    assert!(
        last.as_ref()
            .and_then(Value::as_str)
            .is_some_and(|t| t.contains("(edited)")),
        "{last:?}"
    );

    // a budget spent: what's left of the run waits for more (a lane of its own server, one at a time)
    runner
        .put_flow(flow(json!({
            "format": 1, "id": "budgeted", "triggers": ["manual"], "budget": {"max_cost": 1.0},
            "nodes": [{"id": "ask", "step": "llm.prompt", "params": {
                "prompt": "Name the speakers: {text}", "provider": "custom",
                "base_url": format!("{}/v1", model.url), "model": "fake-1"}}]
        }))?)
        .map_err(|p| fail(format!("{p:?}")))?;
    let run5 = start("budgeted", vec![m1, m2])?;
    wait_for(&runner, &run5, "the budget spent", |_, items| {
        items.iter().any(|i| i.state == "done") && items.iter().any(|i| i.state == "blocked")
    })?;
    let items = runner
        .items(&run5, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    let blocked = items
        .iter()
        .find(|i| i.state == "blocked")
        .cloned()
        .unwrap_or_default();
    assert_eq!(
        blocked.failure,
        Some(fusion_flow::FailureClass::Blocked {
            needs: "budget".into()
        }),
        "{items:?}"
    );
    assert_eq!(
        blocked.lane,
        format!("remote:llm:custom@127.0.0.1:{}", model.port)
    );
    runner.cancel(&run5).map_err(|e| fail(e.to_string()))?;

    // an address flows.json doesn't allow: refused
    runner
        .put_flow(flow(json!({
            "format": 1, "id": "refused", "triggers": ["manual"],
            "nodes": [{"id": "send", "step": "http.request", "params": {"url": "http://127.0.0.1:9/x"}}]
        }))?)
        .map_err(|p| fail(format!("{p:?}")))?;
    let run6 = start("refused", vec![m1])?;
    wait_for(&runner, &run6, "the refusal", |_, items| {
        state_of(items, "send") == "failed"
    })?;
    let items = runner
        .items(&run6, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    let error = item(&items, "send")
        .and_then(|i| i.error.clone())
        .unwrap_or_default();
    assert!(error.contains("http_allow"), "{error}");
    assert_eq!(hook.requests().len(), 4, "nothing more was sent");

    rt.block_on(runner.stop(Duration::from_secs(5)));
    Ok(())
}

#[test]
fn a_model_server_that_isnt_running_is_waited_for() -> Result<()> {
    let _turn = model_turn_blocking();
    // Settings › AI names a server that isn't running: nothing listens on its port yet
    let port = free_port();
    let d = dir("server-down")?;
    let (home, api) = home_with_model(&d, &format!("http://127.0.0.1:{port}"), "")?;
    std::fs::write(
        home.join("flows.json"),
        json!({"classes": {"remote": {"llm:main": 2}}}).to_string(),
    )
    .map_err(os)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(|e| fail(e.to_string()))?;
    let st = engine::open(&api.db_path())?;
    let store = Arc::new(CatalogueOutputs::new(
        st.clone(),
        DerivedStore::for_home(&home, &api.env),
        settings::made_store(&home, &api.env),
    ));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store,
        Arc::new(CatalogueResources::new(st.clone())),
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.lanes = settings::load(&home).classes;
    cfg.commit_ms = 20;
    // the waits between tries, short for the test (15 s doubling to 5 minutes in the app)
    cfg.down_first_s = 0.3;
    cfg.down_max_s = 0.6;
    let runner = Runner::start(
        cfg,
        crate::catalog().map_err(|p| fail(format!("{p:?}")))?,
        Arc::new(AppHost(App::bare(api.clone()))),
    )
    .map_err(fail)?;
    runner
        .put_flow(flow(json!({
            "format": 1, "id": "summarise", "triggers": ["manual"],
            "nodes": [{"id": "ask", "step": "llm.prompt", "params": {"prompt": "Summarise in one line: {text}"}}]
        }))?)
        .map_err(|p| fail(format!("{p:?}")))?;
    let ids = vec![
        fusion_resources::model::for_media(&st, 1)?,
        fusion_resources::model::for_media(&st, 2)?,
    ];
    let run = runner
        .start_run("summarise", Scope::Ids { ids }, RunOptions::default())
        .map_err(|p| fail(format!("{p:?}")))?;

    // both wait for the server, in plain words, with no try counted and no re-check of their own
    let down = Some(FailureClass::Blocked {
        needs: "llm:main:down".into(),
    });
    wait_for(
        &runner,
        &run,
        "both items waiting for the server",
        |_, items| items.len() == 2 && items.iter().all(|i| i.failure == down),
    )?;
    let items = runner
        .items(&run, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    for it in &items {
        assert_eq!(
            (it.state.as_str(), it.attempt, it.next_at),
            ("blocked", 0, None),
            "{it:?}"
        );
        assert_eq!(
            it.error.as_deref(),
            Some(
                "down: llm:main isn't answering. These items wait and go on by themselves once it answers."
            )
        );
    }
    // tries go on while it's down (one at a time, then a longer wait), and still count nothing
    std::thread::sleep(Duration::from_millis(1500));
    // (looked at between two tries: one being made this instant counts itself until it's given back)
    wait_for(
        &runner,
        &run,
        "both still waiting, with no try counted",
        |_, items| items.len() == 2 && items.iter().all(|i| i.failure == down && i.attempt == 0),
    )?;
    assert_eq!(
        runner.run_info(&run).map(|i| i.state).unwrap_or_default(),
        "running"
    );

    // the server comes up where it was expected: the items go on by themselves, no retry asked for
    let model = Fake::start_at(port, model_server());
    wait_for(&runner, &run, "the run to end", |s, items| {
        s == "done" && items.iter().all(|i| i.state == "done")
    })?;
    let items = runner
        .items(&run, &ItemFilter::default(), None, 100)
        .map_err(|e| fail(e.to_string()))?;
    for it in &items {
        assert_eq!((it.state.as_str(), it.attempt), ("done", 1), "{it:?}");
    }
    assert_eq!(
        model.count("/v1/chat"),
        2,
        "one try got through, then the other went at once"
    );
    rt.block_on(runner.stop(Duration::from_secs(5)));
    Ok(())
}
