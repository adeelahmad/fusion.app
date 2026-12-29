//! The dataset steps (P8): each on its own over a copy of the fixture (graph_owner_names: Ali, whose voice is voice 2),
//! the model steps against a stand-in that answers the dataset prompts (fake.rs), then the built-in flow
//! `dataset-work-tech` end to end through a runner of its own: rows wait for review, the review items wait for the
//! owner, the version step waits for the freeze, the export is read back and checked.

use std::sync::Arc;
use std::time::{Duration, Instant};

use fusion_config::Result;
use fusion_datasets::rows::{Example, Passage, Selection, examples_of, passages_of};
use fusion_datasets::store;
use fusion_flow::step::{Step, Values};
use fusion_flow::{
    FailureClass, Flow, HookEvent, ItemFilter, ItemInfo, ItemState, RunId, RunOptions, Runner,
    RunnerConfig, Scope,
};
use fusion_resources::DerivedStore;
use fusion_resources::engine::{self, CatalogueOutputs, CatalogueResources};
use serde_json::{Value, json};

use super::fake::{Answer, Body, Fake, Got, Script};
use super::llm::{home_with_model, recording};
use super::{AppHost, Dir, Kept, dir, env_for, fail, model_turn_blocking, os, run_step};
use crate::{App, builtin, data, settings};

fn step(kind: &str) -> Result<Arc<dyn Step>> {
    data::steps()
        .into_iter()
        .find(|s| s.spec().kind == kind)
        .ok_or_else(|| fail(format!("no step {kind}")))
}

pub fn sse(answer: &str, model: &str) -> Answer {
    let piece = |v: &Value| format!("data: {v}\n\n").into_bytes();
    let mut pieces: Vec<(u64, Vec<u8>)> = answer
        .chars()
        .collect::<Vec<_>>()
        .chunks(40)
        .map(|c| (0, piece(&json!({"model": model, "choices": [{"index": 0, "delta": {"content": c.iter().collect::<String>()}}]}))))
        .collect();
    pieces.push((
        0,
        piece(&json!({"choices": [{"index": 0, "delta": {}, "finish_reason": "stop"}]})),
    ));
    pieces.push((0, piece(&json!({"choices": [], "usage": {"prompt_tokens": 50, "completion_tokens": 20, "total_tokens": 70}}))));
    pieces.push((0, b"data: [DONE]\n\n".to_vec()));
    Answer {
        status: 200,
        headers: vec![("Content-Type".into(), "text/event-stream".into())],
        body: Body::Pieces(pieces),
        delay_ms: 0,
    }
}

/// The stand-in for the dataset prompts: pairs from each `Me:` line (its answer the line; a line saying "leak" gets
/// an answer naming Khan, as a model bringing a name back would), scores (a question about "weak" scores 0 on topic),
/// topics (Work and tech fits).
pub fn dataset_model() -> Script {
    Arc::new(|g: &Got| {
        if g.path.ends_with("/api/show") {
            return Answer::json(200, &json!({"parameters": "num_ctx 8192"}));
        }
        let body = g.json();
        let model = body["model"].as_str().unwrap_or("").to_string();
        let last = body["messages"]
            .as_array()
            .and_then(|m| m.iter().rev().find(|x| x["role"] == "user"))
            .and_then(|x| x["content"].as_str())
            .unwrap_or("")
            .to_string();
        let answer = if last.contains("question-and-answer pairs about") {
            let n: usize = last
                .split("Write up to ")
                .nth(1)
                .and_then(|r| r.split(' ').next())
                .and_then(|x| x.parse().ok())
                .unwrap_or(3);
            let passage = last.split("Passage:\n").nth(1).unwrap_or("");
            let pairs: Vec<Value> = passage
                .lines()
                .filter_map(|l| l.strip_prefix("Me: "))
                .take(n)
                .map(|said| {
                    let topic: String = said.split_whitespace().take(5).collect::<Vec<_>>().join(" ");
                    let answer = if said.contains("leak") { format!("{said}; Khan said so too") } else { said.to_string() };
                    json!({"question": format!("What did you say about {topic}?"), "answer": answer})
                })
                .collect();
            json!({"pairs": pairs}).to_string()
        } else if last.contains("Score each question-and-answer pair") {
            let qs: Vec<&str> = last.lines().filter(|l| l.contains(". Q: ")).collect();
            let scores: Vec<Value> = qs
                .iter()
                .enumerate()
                .map(|(i, q)| json!({"n": i + 1, "grounded": 5, "useful": 4, "on_topic": if q.contains("weak") { 0 } else { 4 }}))
                .collect();
            json!({"scores": scores}).to_string()
        } else if last.contains("Which of these topics") {
            json!({"topics": [{"name": "Work and tech", "fits": true, "confidence": 90}]})
                .to_string()
        } else {
            "ok".to_string()
        };
        sse(&answer, &model)
    })
}

/// A home on the stand-in, Ali the owner.
fn home(d: &Dir, url: &str) -> Result<(std::path::PathBuf, Arc<fusion_reads::api::Api>)> {
    home_with_model(d, url, "graph_owner_names: [Ali]\nai_max_tokens: 2000\n")
}

fn passage(n: usize, text: &str) -> Passage {
    Passage {
        n,
        text: text.into(),
        idx0: Some(n as i64 * 3),
        idx1: Some(n as i64 * 3 + 2),
        t0: Some(n as f64 * 20.0),
        t1: Some(n as f64 * 20.0 + 15.0),
        me_chars: 80,
        topics: vec!["Work and tech".into()],
        ..Passage::default()
    }
}

fn values(port: &str, v: Value) -> Values {
    Values::from([(port.to_string(), v)])
}

#[test]
fn select_topics_and_window() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(dataset_model());
    let d = dir("data-select")?;
    let (_home, api) = home(&d, &model.url)?;
    let env = env_for(&api, &d);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let select = step("data.select")?;
    // recording 2: Ali is S1, 18 of its 36 lines
    let r2 = recording(&api, 2)?;
    let out = rt
        .block_on(run_step(
            &*select,
            &env,
            &r2,
            json!({}),
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let sel: Selection =
        serde_json::from_value(out.values["selection"].clone()).map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (sel.me_lines, sel.lines.len(), sel.lines[0].who.as_str()),
        (18, 36, "me")
    );
    assert!(
        sel.lines
            .iter()
            .all(|l| l.who == "me" || l.who == "other 1")
    );
    // the song: no transcript, nothing goes on
    let r6 = recording(&api, 6)?;
    let none = rt
        .block_on(run_step(
            &*select,
            &env,
            &r6,
            json!({}),
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert!(none.values.is_empty());
    // a voice nobody has: not blocked; every speaker's lines count as yours (the trace says so)
    let all = rt
        .block_on(run_step(
            &*select,
            &env,
            &r2,
            json!({"voices": ["Nobody"]}),
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let all: Selection =
        serde_json::from_value(all.values["selection"].clone()).map_err(|e| fail(e.to_string()))?;
    assert_eq!((all.me_lines, all.lines.len(), all.others), (36, 36, 0));
    assert!(all.lines.iter().all(|l| l.who == "me"));

    // topics by keywords: the budget meeting is work and tech, the launch planning isn't; the topic is proposed
    let topics = step("data.topics")?;
    let params = json!({"topics": ["Work and tech"], "keywords": builtin::WORK_TECH_WORDS.as_slice(), "min_hits": 3});
    let on = rt
        .block_on(run_step(
            &*topics,
            &env,
            &r2,
            params.clone(),
            values("selection", out.values["selection"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let tagged: Selection =
        serde_json::from_value(on.values["selection"].clone()).map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        tagged
            .topics
            .first()
            .map(|t| (t.name.as_str(), t.by.as_str())),
        Some(("Work and tech", "keywords"))
    );
    let r1 = recording(&api, 1)?;
    let s1 = rt
        .block_on(run_step(
            &*select,
            &env,
            &r1,
            json!({}),
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let off = rt
        .block_on(run_step(
            &*topics,
            &env,
            &r1,
            params.clone(),
            values("selection", s1.values["selection"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert!(off.values.is_empty(), "the launch planning isn't work");
    let st = api.store()?;
    let proposed = fusion_reads::db::scalar(
        &st,
        "SELECT state FROM onto_topics WHERE name = 'Work and tech'",
        &[],
    )?
    .to_str();
    assert_eq!(proposed, "proposed");
    // the ontology's own words win: the owner makes the topic about the launch party
    let before = topics.memo_extra(&params, &r1, &Values::new(), &env);
    fusion_reads::db::exec(
        &st,
        "UPDATE onto_topics SET keywords = '[\"party\"]', state = 'accepted'",
        &[],
    )?;
    fusion_reads::db::commit(&st)?;
    assert_ne!(
        topics.memo_extra(&params, &r1, &Values::new(), &env),
        before,
        "a topic changed is new work"
    );
    let now_on = rt
        .block_on(run_step(
            &*topics,
            &env,
            &r1,
            params.clone(),
            values("selection", s1.values["selection"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert!(now_on.values.contains_key("selection"));
    // by a model
    let by_model = rt
        .block_on(run_step(
            &*topics,
            &env,
            &r2,
            json!({"topics": ["Work and tech"], "by": "model"}),
            values("selection", out.values["selection"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let tagged2: Selection = serde_json::from_value(by_model.values["selection"].clone())
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        tagged2.topics.first().map(|t| (t.score, t.by.as_str())),
        Some((90, "model"))
    );
    assert_eq!(topics.lane(&json!({"by": "model"})), "remote:llm:main");
    assert_eq!(topics.lane(&json!({})), "cpu");

    // passages: the owner's lines with what came before, roles not names, the topics carried
    let window = step("data.window")?;
    let w = rt
        .block_on(run_step(
            &*window,
            &env,
            &r2,
            json!({}),
            values("selection", on.values["selection"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let ps = passages_of(&w.values["passages"]).map_err(fail)?;
    assert_eq!(ps.len(), 3, "18 lines of Ali's, 6 to a passage");
    assert!(
        ps[0].text.starts_with("Me: let's go through the budget")
            && ps[0].text.contains("\nOther 1: the contractor")
    );
    assert!(ps.iter().all(|p| p.topics == ["Work and tech"]
        && !p.text.contains("Ali")
        && p.steps == ["data.window@1"]));
    Ok(())
}

#[test]
fn mask_pairs_judge_filter() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(dataset_model());
    let d = dir("data-mask")?;
    let (home, api) = home(&d, &model.url)?;
    let env = env_for(&api, &d);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let r2 = recording(&api, 2)?;
    let raw = vec![
        passage(
            0,
            "Other 1: did Khan send the quote?\nMe: yes, Khan quoted twelve lakh; call him on 0412 345 678\nMe: the weak part is the plumbing estimate for the kitchen",
        ),
        passage(
            1,
            "Me: card 4111 1111 1111 1111 pays the server bill, mail ali.raza@example.com for the leak report",
        ),
    ];
    let mask = step("data.mask")?;
    // unmasked passages are never sent to a model
    let pairs = step("data.pairs.llm")?;
    let refused = rt.block_on(run_step(
        &*pairs,
        &env,
        &r2,
        json!({}),
        values("passages", json!(raw)),
        &Kept::default(),
    ));
    assert!(refused.is_err_and(|e| e.kind == "not masked"));
    assert_eq!(model.count("/v1/chat"), 0);
    let m = rt
        .block_on(run_step(
            &*mask,
            &env,
            &r2,
            json!({"dataset": "work-tech-qa"}),
            values("passages", json!(raw)),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let masked = passages_of(&m.values["passages"]).map_err(fail)?;
    let all = serde_json::to_string(&masked).unwrap_or_default();
    for o in [
        "Khan",
        "0412 345 678",
        "4111",
        "ali.raza@example.com",
        "Ali",
    ] {
        assert!(!all.contains(o), "{o:?} left in {all}");
    }
    assert!(
        masked
            .iter()
            .all(|p| p.masked && p.dataset.as_deref() == Some("work-tech-qa"))
    );
    let khan: Vec<&str> = masked[0]
        .pii
        .iter()
        .filter(|s| s.rule == "graph.person")
        .map(|s| s.mask.as_str())
        .collect();
    assert_eq!(khan.len(), 2);
    assert_eq!(khan[0], khan[1], "the same name, the same pseudonym");
    // the key: made once in the home, owner-only, never in what's masked
    let key = std::fs::read_to_string(home.join("datasets.key")).map_err(os)?;
    assert!(!all.contains(key.trim()));
    let again = rt
        .block_on(run_step(
            &*mask,
            &env,
            &r2,
            json!({"dataset": "work-tech-qa"}),
            values("passages", json!(raw)),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(
        again.values["passages"], m.values["passages"],
        "masking is deterministic"
    );
    let other = rt
        .block_on(run_step(
            &*mask,
            &env,
            &r2,
            json!({"dataset": "other-qa", "how": {"phone": "redact"}}),
            values("passages", json!(raw)),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let o = passages_of(&other.values["passages"]).map_err(fail)?;
    assert!(
        o[0].text.contains("[PHONE]") && !o[0].text.contains(khan[0]),
        "another dataset, other pseudonyms: {}",
        o[0].text
    );

    // pairs from the masked passages; a name the model brings back is masked again
    let kept = Kept::default();
    let p = rt
        .block_on(run_step(
            &*pairs,
            &env,
            &r2,
            json!({"per_passage": 3}),
            values("passages", m.values["passages"].clone()),
            &kept,
        ))
        .map_err(|e| fail(e.message))?;
    let ex = examples_of(&p.values["examples"]).map_err(fail)?;
    assert_eq!(ex.len(), 3);
    assert!(
        ex.iter()
            .all(|e| e.dataset.as_deref() == Some("work-tech-qa")
                && e.trace.models.contains_key("pairs"))
    );
    let text = serde_json::to_string(&ex).unwrap_or_default();
    assert!(
        !text.contains("Khan") && text.contains("[PERSON_"),
        "{text}"
    );
    assert!(
        ex[0].row.data["context"]
            .as_str()
            .is_some_and(|c| c.starts_with("Other 1: did [PERSON_"))
    );
    assert_eq!(ex[0].at.passage, Some(0));
    assert!(p.cost.is_some_and(|c| c > 0.0));
    // from the checkpoint: no model call again
    let calls = model.count("/v1/chat");
    let p2 = rt
        .block_on(run_step(
            &*pairs,
            &env,
            &r2,
            json!({"per_passage": 3}),
            values("passages", m.values["passages"].clone()),
            &kept,
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(
        (model.count("/v1/chat"), p2.values["examples"].clone()),
        (calls, p.values["examples"].clone())
    );

    // scored, then filtered: the weak one (no use for the topic) and a near copy go
    let judge = step("data.judge")?;
    let j = rt
        .block_on(run_step(
            &*judge,
            &env,
            &r2,
            json!({}),
            values("examples", p.values["examples"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let scored = examples_of(&j.values["examples"]).map_err(fail)?;
    let scores: Vec<i64> = scored
        .iter()
        .map(|e| e.row.data["judge"]["score"].as_i64().unwrap_or(-1))
        .collect();
    assert_eq!(scores, [90, 70, 90]);
    assert!(
        scored.iter().zip(&ex).all(|(a, b)| a.digest != b.digest),
        "a score is part of the row"
    );
    let mut twice: Vec<Example> = scored.clone();
    let mut copy = scored[0].clone();
    copy.row.output.push('.');
    copy.refresh();
    twice.push(copy);
    let filter = step("data.filter")?;
    let f = rt
        .block_on(run_step(
            &*filter,
            &env,
            &r2,
            json!({"min_score": 75}),
            values("examples", json!(twice)),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let left = examples_of(&f.values["examples"]).map_err(fail)?;
    assert_eq!(left.len(), 2);
    let why: Vec<String> = f.values["dropped"]
        .as_array()
        .map(|a| {
            a.iter()
                .map(|x| x["why"].as_str().unwrap_or("").to_string())
                .collect()
        })
        .unwrap_or_default();
    assert_eq!(
        why,
        ["scored 70%, under 75%", "nearly the same as one kept"]
    );
    Ok(())
}

#[test]
fn split_review_version_export() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(dataset_model());
    let d = dir("data-split")?;
    let (home, api) = home(&d, &model.url)?;
    let env = env_for(&api, &d);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let r2 = recording(&api, 2)?;
    let mask = step("data.mask")?;
    let raw = vec![passage(
        0,
        "Other 1: the deploy?\nMe: the deploy goes out on Friday after the database migration\nMe: Khan reviews the API change first",
    )];
    let m = rt
        .block_on(run_step(
            &*mask,
            &env,
            &r2,
            json!({"dataset": "work-tech-qa"}),
            values("passages", json!(raw)),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let p = rt
        .block_on(run_step(
            &*step("data.pairs.llm")?,
            &env,
            &r2,
            json!({}),
            values("passages", m.values["passages"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    // split: every pair of the recording in one split, into the draft, waiting for review
    let split = step("data.split")?;
    let s = rt
        .block_on(run_step(
            &*split,
            &env,
            &r2,
            json!({}),
            values("examples", p.values["examples"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let ex = examples_of(&s.values["examples"]).map_err(fail)?;
    assert_eq!(ex.len(), 2);
    let want = fusion_datasets::shape::split_of(
        "fusion-1",
        &r2.content_digest().unwrap_or_default(),
        80,
        10,
    );
    assert!(
        ex.iter()
            .all(|e| e.split.as_deref() == Some(want) && e.version == Some(1))
    );
    assert_eq!(
        s.values["version"],
        json!({"dataset": "work-tech-qa", "version": 1})
    );
    let st = api.store()?;
    let ds = store::find(&st, "work-tech-qa")?.ok_or_else(|| fail("no dataset"))?;
    let v1 = store::version(&st, ds.id, 1)?.ok_or_else(|| fail("no v1"))?;
    assert_eq!(store::counts(&st, v1.id)?["review"], json!(2));
    // the owner drops one; the review step (approved) keeps the other
    store::decide(
        &st,
        &v1,
        &[store::Decision {
            row: ex[1].digest.clone(),
            keep: false,
            note: None,
        }],
        None,
        "owner",
    )?;
    let review = step("data.review")?;
    assert!(review.spec().gate);
    let r = rt
        .block_on(run_step(
            &*review,
            &env,
            &r2,
            json!({}),
            values("examples", s.values["examples"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let kept = examples_of(&r.values["examples"]).map_err(fail)?;
    assert_eq!(
        kept.iter().map(|e| e.digest.clone()).collect::<Vec<_>>(),
        [ex[0].digest.clone()]
    );
    let c = store::counts(&st, v1.id)?;
    assert_eq!(
        (c["kept"].clone(), c["dropped"].clone(), c["review"].clone()),
        (json!(1), json!(1), json!(0))
    );
    // version: blocked until the owner freezes, then on with the frozen version
    let version = step("data.version")?;
    let blocked = rt
        .block_on(run_step(
            &*version,
            &env,
            &r2,
            json!({}),
            values("examples", r.values["examples"].clone()),
            &Kept::default(),
        ))
        .err()
        .ok_or_else(|| fail("not blocked"))?;
    assert_eq!(
        blocked.class,
        FailureClass::Blocked {
            needs: "dataset:work-tech-qa:v1".into()
        }
    );
    assert!(blocked.message.contains("Datasets page"));
    let store::Freeze::Frozen { digest, .. } = store::freeze(&st, &v1, false)? else {
        return Err(fail("not frozen"));
    };
    let v = rt
        .block_on(run_step(
            &*version,
            &env,
            &r2,
            json!({}),
            values("examples", r.values["examples"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(v.values["version"]["digest"], json!(digest));
    // the export: written, read back; asked again, the same
    let export = step("data.export.jsonl")?;
    let e = rt
        .block_on(run_step(
            &*export,
            &env,
            &r2,
            json!({}),
            values("version", v.values["version"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(
        (
            e.values["file"]["already"].clone(),
            e.values["file"]["digest"].clone()
        ),
        (json!(false), json!(digest))
    );
    let file = home
        .join("datasets/work-tech-qa/v1")
        .join(e.values["file"]["files"][0]["name"].as_str().unwrap_or(""));
    let line = fusion_crypt::door::read_to_string(&file).map_err(os)?;
    assert!(line.contains(&ex[0].digest) && !line.contains("Khan"));
    let e2 = rt
        .block_on(run_step(
            &*export,
            &env,
            &r2,
            json!({}),
            values("version", v.values["version"].clone()),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(e2.values["file"]["already"], json!(true));
    // a step with no dataset to go on says so
    let none = rt.block_on(run_step(
        &*split,
        &env,
        &r2,
        json!({}),
        values(
            "examples",
            json!([{"row": {"kind": "pair", "input": "q", "output": "a"}, "digest": ""}]),
        ),
        &Kept::default(),
    ));
    assert!(none.is_err_and(|e| e.kind == "no dataset"));
    Ok(())
}

fn wait_for(
    runner: &Runner,
    run: &RunId,
    what: &str,
    f: impl Fn(&str, &[ItemInfo]) -> bool,
) -> Result<Vec<ItemInfo>> {
    let end = Instant::now() + Duration::from_secs(60);
    loop {
        let state = runner.run_info(run).map(|i| i.state).unwrap_or_default();
        let items = runner
            .items(run, &ItemFilter::default(), None, 1000)
            .unwrap_or_default();
        if f(&state, &items) {
            return Ok(items);
        }
        if Instant::now() > end {
            return Err(fail(format!(
                "timed out waiting for {what}: {state} {:?}",
                items
                    .iter()
                    .map(|i| (i.resource, i.node.clone(), i.state.clone(), i.error.clone()))
                    .collect::<Vec<_>>()
            )));
        }
        std::thread::sleep(Duration::from_millis(50));
    }
}

#[test]
fn the_first_dataset_end_to_end() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(dataset_model());
    let d = dir("data-e2e")?;
    let (home, api) = home(&d, &model.url)?;
    let rt = tokio::runtime::Builder::new_multi_thread()
        .worker_threads(2)
        .enable_all()
        .build()
        .map_err(os)?;
    let st = engine::open(&api.db_path())?;
    let store_out = Arc::new(CatalogueOutputs::new(
        st.clone(),
        DerivedStore::for_home(&home, &api.env),
        settings::made_store(&home, &api.env),
    ));
    let mut cfg = RunnerConfig::new(
        home.join("flows.db"),
        d.0.join("cache/flows"),
        store_out,
        Arc::new(CatalogueResources::new(st.clone())),
    );
    cfg.handle = Some(rt.handle().clone());
    cfg.commit_ms = 20;
    let runner = Runner::start(
        cfg,
        crate::catalog().map_err(|p| fail(format!("{p:?}")))?,
        Arc::new(AppHost(App::bare(api.clone()))),
    )
    .map_err(fail)?;
    for f in builtin::flows().map_err(|p| fail(format!("{p:?}")))? {
        runner.put_flow(f).map_err(|p| fail(format!("{p:?}")))?;
    }
    let flow: Flow = runner
        .flow(builtin::DATASET_WORK_TECH)
        .ok_or_else(|| fail("not taken"))?;
    assert_eq!(flow.nodes.len(), 11);
    let ids: Vec<i64> = (1..=6)
        .map(|m| fusion_resources::model::for_media(&st, m))
        .collect::<Result<_>>()?;
    let run = runner
        .start_run(
            builtin::DATASET_WORK_TECH,
            Scope::Ids { ids: ids.clone() },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    // the work-and-tech recordings reach the review and wait; the rest stop early
    let items = wait_for(&runner, &run, "the review items", |_, items| {
        items
            .iter()
            .filter(|i| i.node == "review" && i.state == "waiting")
            .count()
            == 3
            && items
                .iter()
                .all(|i| i.state != "running" && i.state != "ready")
    })?;
    let waiting: Vec<&ItemInfo> = items
        .iter()
        .filter(|i| i.node == "review" && i.state == "waiting")
        .collect();
    let on_topic: Vec<i64> = waiting.iter().map(|i| i.resource).collect();
    let media_of = |r: i64| ids.iter().position(|x| *x == r).map(|p| p as i64 + 1);
    let mut recs: Vec<i64> = on_topic.iter().filter_map(|r| media_of(*r)).collect();
    recs.sort_unstable();
    assert_eq!(
        recs,
        [2, 3, 5],
        "the budget meeting, the call about the renovation, the budget review"
    );
    let pst = api.store()?;
    let ds = store::find(&pst, "work-tech-qa")?.ok_or_else(|| fail("no dataset"))?;
    let v1 = store::version(&pst, ds.id, 1)?.ok_or_else(|| fail("no v1"))?;
    let c = store::counts(&pst, v1.id)?;
    assert!(
        c["review"].as_i64().unwrap_or(0) > 0 && c["kept"] == json!(0),
        "{c}"
    );
    // no leak across splits: each recording's rows in one split (the fixture's two budget recordings say the same
    // words: their rows are the same rows, stored once, in the split of the one whose run put them in first)
    let rows = store::members(&pst, v1.id, None, None, 0, 1000)?;
    let mut by_rec: std::collections::BTreeMap<i64, std::collections::BTreeSet<String>> =
        Default::default();
    for r in &rows {
        by_rec
            .entry(r["resource"].as_i64().unwrap_or(0))
            .or_default()
            .insert(r["split"].as_str().unwrap_or("").into());
        let all = r.to_string();
        assert!(!all.contains("Khan") && !all.contains("Ali"), "{all}");
    }
    assert!(by_rec.values().all(|s| s.len() == 1), "{by_rec:?}");
    // the owner: drops a row of one recording and keeps the rest; approves another's review in the run; rejects nothing
    let first = rows.first().ok_or_else(|| fail("no rows"))?;
    let owner_of = first["resource"].as_i64().unwrap_or(0);
    let done = store::decide(
        &pst,
        &v1,
        &[store::Decision {
            row: first["digest"].as_str().unwrap_or("").into(),
            keep: false,
            note: None,
        }],
        Some((owner_of, true)),
        "owner",
    )?;
    assert_eq!(done.resources, [owner_of]);
    for i in &waiting {
        runner
            .approve(i.id, true)
            .map_err(|e| fail(e.to_string()))?;
    }
    // the version steps wait for the freeze
    wait_for(
        &runner,
        &run,
        "the version steps to wait for the freeze",
        |_, items| {
            items
                .iter()
                .filter(|i| i.node == "freeze" && i.state == "blocked")
                .count()
                == 3
        },
    )?;
    let blocked = runner
        .items(
            &run,
            &ItemFilter {
                node: Some("freeze".into()),
                states: vec![ItemState::Blocked],
                ids: vec![],
                resource: None,
            },
            None,
            10,
        )
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        blocked[0].failure,
        Some(FailureClass::Blocked {
            needs: "dataset:work-tech-qa:v1".into()
        })
    );
    let v1 = store::version(&pst, ds.id, 1)?.ok_or_else(|| fail("no v1"))?;
    let store::Freeze::Frozen { digest, counts, .. } = store::freeze(&pst, &v1, false)? else {
        return Err(fail("not frozen"));
    };
    assert_eq!(counts["review"], json!(0));
    runner.hook(HookEvent::Capability {
        needs: Some(fusion_datasets::frozen_need("work-tech-qa", 1)),
    });
    wait_for(&runner, &run, "the run to finish", |s, _| s == "done")?;
    let items = runner
        .items(
            &run,
            &ItemFilter {
                node: Some("jsonl".into()),
                ..ItemFilter::default()
            },
            None,
            10,
        )
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(items.iter().filter(|i| i.state == "done").count(), 3);
    let dir = home.join("datasets/work-tech-qa/v1");
    let mut kept = Vec::new();
    for f in std::fs::read_dir(&dir).map_err(os)? {
        let p = f.map_err(os)?.path();
        if p.extension().is_some_and(|x| x == "jsonl") {
            for line in fusion_crypt::door::read_to_string(&p).map_err(os)?.lines() {
                let v: Value = serde_json::from_str(line).map_err(|e| fail(e.to_string()))?;
                let row = fusion_datasets::rows::Row::from_value(&v).map_err(fail)?;
                assert_eq!(json!(row.digest()), v["id"]);
                kept.push((row.digest(), v["split"].as_str().unwrap_or("").to_string()));
            }
        }
    }
    assert_eq!(
        fusion_datasets::rows::version_digest(&kept),
        digest,
        "the export gives the version's digest"
    );
    assert_eq!(kept.len() as i64, counts["kept"].as_i64().unwrap_or(-1));
    // the run again: every model step from the memo, nothing new in the dataset (a new draft from v1, as it was)
    let calls = model.count("/v1/chat");
    let run2 = runner
        .start_run(
            builtin::DATASET_WORK_TECH,
            Scope::Ids { ids: vec![ids[1]] },
            RunOptions::default(),
        )
        .map_err(|p| fail(format!("{p:?}")))?;
    let items = wait_for(&runner, &run2, "the second run's review", |_, items| {
        items
            .iter()
            .any(|i| i.node == "review" && i.state == "waiting")
    })?;
    assert!(
        items
            .iter()
            .any(|i| i.node == "pairs" && i.state == "cached")
            && items
                .iter()
                .any(|i| i.node == "judge" && i.state == "cached")
    );
    assert_eq!(model.count("/v1/chat"), calls);
    let v2 = store::version(&pst, ds.id, 2)?.ok_or_else(|| fail("no v2"))?;
    assert_eq!(
        store::counts(&pst, v2.id)?["review"],
        json!(0),
        "decided before: not asked again"
    );
    runner.cancel(&run2).map_err(|e| fail(e.to_string()))?;
    rt.block_on(runner.stop(Duration::from_secs(5)));
    Ok(())
}
