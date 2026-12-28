//! Datasets from documents, topics and pictures (ADR-090): a document's text chunked, masked, its label tree grown,
//! tagged, questions written and answered with reasoning (and improved), conversations, genre-audience pairs, eval
//! questions and a distilled topic, each node against a stand-in model that answers the built-in prompts; and a
//! template changed for the home reaching the model.

use std::sync::{Arc, Mutex};

use fusion_config::Result;
use fusion_datasets::rows::{examples_of, passages_of};
use fusion_flow::Resources as _;
use fusion_flow::step::{Step, Values};
use fusion_resources::engine::{self, CatalogueResources};
use serde_json::{Value, json};

use super::data::sse;
use super::fake::{Answer, Fake, Got, Script};
use super::llm::{home_with_model, recording};
use super::{Kept, dir, env_for, fail, model_turn_blocking, os, run_step};
use crate::{chunk, data, makedata, prompts};

fn step(kind: &str) -> Result<Arc<dyn Step>> {
    makedata::steps()
        .into_iter()
        .chain(chunk::steps())
        .chain(data::steps())
        .find(|s| s.spec().kind == kind)
        .ok_or_else(|| fail(format!("no step {kind}")))
}

/// The stand-in: answers each built-in prompt by what it asks; every user turn it was sent is kept.
fn model(seen: Arc<Mutex<Vec<String>>>) -> Script {
    Arc::new(move |g: &Got| {
        if g.path.ends_with("/api/show") {
            return Answer::json(200, &json!({"parameters": "num_ctx 8192"}));
        }
        let body = g.json();
        let m = body["model"].as_str().unwrap_or("").to_string();
        let last = body["messages"]
            .as_array()
            .and_then(|x| x.iter().rev().find(|x| x["role"] == "user"))
            .and_then(|x| x["content"].as_str())
            .unwrap_or("")
            .to_string();
        seen.lock()
            .unwrap_or_else(|e| e.into_inner())
            .push(last.clone());
        let v = if last.contains("HOME TEMPLATE") {
            json!({"questions": ["From the home's template?"]})
        } else if last.contains("questions that the text below answers") {
            json!({"questions": ["How do you install it on Linux?", "What does it need?"]})
        } else if last.contains("Write the improved answer") {
            json!({"answer": "Run the installer, then restart."})
        } else if last.contains("think it through") {
            json!({"reasoning": "The text says to run the installer.", "answer": "Run the installer."})
        } else if last.contains("Write a conversation") {
            json!({"messages": [{"role": "user", "content": "How do I install it?"},
                                {"role": "assistant", "content": "Run the installer."},
                                {"role": "user", "content": "And then?"},
                                {"role": "assistant", "content": "Restart."}]})
        } else if last.contains("genre and audience pairs") {
            json!({"pairs": [{"genre": "FAQ", "audience": "beginner", "why": "short"},
                             {"genre": "tutorial", "audience": "admin", "why": "steps"}]})
        } else if last.contains("Give the whole tree again") {
            json!({"labels": [{"label": "Install", "children": ["Linux", "macOS"]}, {"label": "Use", "children": []}]})
        } else if last.contains("pick the one label") {
            let n = last.matches("\n[").count();
            json!({"tags": (1..=n.max(1)).map(|i| json!({"n": i, "label": if i % 2 == 1 { "install > linux" } else { "Use" }})).collect::<Vec<_>>()})
        } else if last.contains("sub-topics of this area") {
            json!({"subtopics": ["Pods", "Networking"], "questions": ["What is a pod?", "Why use one?"]})
        } else if last.contains("of these kinds") {
            json!({"questions": [
                {"type": "true_false", "question": "It runs on Linux.", "answer": "True"},
                {"type": "single_choice", "question": "Which?", "choices": ["a", "b", "c", "d"], "answer": "B"},
                {"type": "single_choice", "question": "Broken", "choices": ["a"], "answer": "A"},
                {"type": "open", "question": "Explain install.", "answer": "Run the installer."}]})
        } else {
            json!({})
        };
        sse(&v.to_string(), &m)
    })
}

const DOC: &str = "# Guide\n\n## Install\nRun the installer on Linux or macOS and follow the steps until it says \
done. Ask Khan at khan@example.com if it fails.\n\n## Use\nOpen the app, pick a file and press go; it is ready when \
the light is green.\n";

#[test]
fn documents_become_questions_answers_conversations_and_evals() -> Result<()> {
    let _turn = model_turn_blocking();
    let seen = Arc::new(Mutex::new(Vec::new()));
    let fake = Fake::start(model(seen.clone()));
    let d = dir("makedata")?;
    let (home, api) = home_with_model(
        &d,
        &fake.url,
        "graph_owner_names: [Ali]\nai_max_tokens: 2000\n",
    )?;
    let env = env_for(&api, &d);
    let r = recording(&api, 2)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let run = |kind: &str, params: Value, inputs: Values| -> Result<fusion_flow::StepOutputs> {
        let s = step(kind)?;
        rt.block_on(run_step(&*s, &env, &r, params, inputs, &Kept::default()))
            .map_err(|e| fail(format!("{kind}: {}", e.message)))
    };
    let one = |port: &str, v: &Value| Values::from([(port.to_string(), v.clone())]);

    // chunks at headings, each with its heading, then masked
    let out = run("text.chunk", json!({"min": 10}), one("text", &json!(DOC)))?;
    let ps = passages_of(&out.values["passages"]).map_err(fail)?;
    // (the title with nothing under it goes with the first section)
    assert_eq!(ps.len(), 2, "{ps:?}");
    assert_eq!(ps[0].heading.as_deref(), Some("Guide › Install"));
    assert!(ps[0].text.starts_with("# Guide") && ps[1].span.is_some());
    // a model is never sent an unmasked chunk
    let e = run(
        "data.questions",
        json!({}),
        one("passages", &out.values["passages"]),
    );
    assert!(e.is_err_and(|e| e.message.contains("isn't masked")));
    let masked = run(
        "data.mask",
        json!({"dataset": "doc-qa"}),
        one("passages", &out.values["passages"]),
    )?;
    let mp = &masked.values["passages"];
    assert!(!mp.to_string().contains("khan@example.com"));

    // the label tree grows and is kept with the dataset; chunks are tagged with its labels
    let lab = run("data.labels", json!({}), one("passages", mp))?;
    assert_eq!(
        lab.values["labels"][0]["children"],
        json!(["Linux", "macOS"])
    );
    assert_eq!(makedata::load_tree(&home, "doc-qa").len(), 2);
    let tagged = run(
        "data.tag",
        json!({}),
        Values::from([
            ("passages".into(), lab.values["passages"].clone()),
            ("labels".into(), lab.values["labels"].clone()),
        ]),
    )?;
    let tp = passages_of(&tagged.values["passages"]).map_err(fail)?;
    assert_eq!(tp[0].topics, vec!["Install › Linux".to_string()]);
    assert_eq!(tp[1].topics, vec!["Use".to_string()]);

    // genre and audience: each chunk once per pair, carrying it
    let ga = run(
        "data.ga",
        json!({"pairs": 2}),
        one("passages", &tagged.values["passages"]),
    )?;
    let gp = passages_of(&ga.values["passages"]).map_err(fail)?;
    assert_eq!(gp.len(), 4);
    assert_eq!(
        gp[1].ga,
        Some(json!({"genre": "tutorial", "audience": "admin"}))
    );

    // questions (no answers yet), then answers with their reasoning, improved
    let q = run(
        "data.questions",
        json!({"per_chunk": 2}),
        one("passages", &tagged.values["passages"]),
    )?;
    let qs = examples_of(&q.values["examples"]).map_err(fail)?;
    assert_eq!(qs.len(), 4);
    assert!(qs.iter().all(|e| e.row.kind == "pair"
        && e.row.output.is_empty()
        && e.row.data["context"].is_string()));
    assert_eq!(qs[0].row.data["topics"], json!(["Install › Linux"]));
    let a = run(
        "data.answers",
        json!({"improve": true}),
        one("examples", &q.values["examples"]),
    )?;
    let ans = examples_of(&a.values["examples"]).map_err(fail)?;
    assert_eq!(ans.len(), 4);
    assert_eq!(ans[0].row.output, "Run the installer, then restart.");
    assert_eq!(
        ans[0].row.data["cot"],
        json!("The text says to run the installer.")
    );
    assert_eq!(ans[0].row.data["improved"], json!(true));
    assert_ne!(ans[0].digest, qs[0].digest);

    // conversations: the whole chat in data.messages, first question in, last answer out
    let dl = run("data.dialogue", json!({"turns": 2}), one("passages", mp))?;
    let conv = examples_of(&dl.values["examples"]).map_err(fail)?;
    assert_eq!(conv.len(), 2);
    assert_eq!(conv[0].row.kind, "conversation");
    assert_eq!(
        (conv[0].row.input.as_str(), conv[0].row.output.as_str()),
        ("How do I install it?", "Restart.")
    );
    assert_eq!(
        conv[0].row.data["messages"].as_array().map(Vec::len),
        Some(4)
    );

    // eval questions: the broken one left out; answers in the form an exact match checks
    let ev = run("eval.questions", json!({}), one("passages", mp))?;
    let evs = examples_of(&ev.values["examples"]).map_err(fail)?;
    assert_eq!(evs.len(), 6);
    let outs: Vec<&str> = evs.iter().take(3).map(|e| e.row.output.as_str()).collect();
    assert_eq!(outs, vec!["true", "B", "Run the installer."]);
    assert_eq!(evs[1].row.data["type"], json!("single_choice"));

    // a topic distilled with no documents: a tree and questions tagged with their area
    let ds = run(
        "data.distill",
        json!({"topic": "Kubernetes", "dataset": "distilled", "depth": 2, "per_area": 2}),
        Values::new(),
    )?;
    let dq = examples_of(&ds.values["examples"]).map_err(fail)?;
    assert_eq!(dq.len(), 6, "root 2 + 2 areas × 2");
    assert_eq!(dq[2].row.data["topics"], json!(["Pods"]));
    assert_eq!(
        ds.values["labels"],
        json!([{"label": "Pods", "children": []}, {"label": "Networking", "children": []}])
    );

    // the home's template reaches the model; the node's own wins over it
    std::fs::write(
        home.join("prompts.json"),
        json!({"format": 1, "templates": {"questions": {"prompt": "HOME TEMPLATE {n}: {text}"}}})
            .to_string(),
    )
    .map_err(os)?;
    let q2 = run("data.questions", json!({}), one("passages", mp))?;
    let first = examples_of(&q2.values["examples"]).map_err(fail)?;
    assert_eq!(first[0].row.input, "From the home's template?");
    assert!(
        prompts::list(&home)["templates"][0]["changed"]
            .as_bool()
            .unwrap_or(false)
    );
    let sent = seen.lock().unwrap_or_else(|e| e.into_inner()).clone();
    assert!(sent.iter().any(|t| t.starts_with("HOME TEMPLATE 5:")));
    // nothing unmasked went out
    assert!(sent.iter().all(|t| !t.contains("khan@example.com")));
    Ok(())
}

/// Questions about a picture, its picture kept beside the row: the role lets a dataset node keep it.
#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn a_picture_becomes_questions_with_the_picture_kept() -> Result<()> {
    let _turn = super::model_turn().await;
    let fake = Fake::start(Arc::new(|g: &Got| {
        let m = g.json()["model"].as_str().unwrap_or("").to_string();
        let v = json!({"pairs": [{"question": "What colour is the sign?", "answer": "Red."}]});
        sse(&v.to_string(), &m)
    }));
    let d = dir("imageqa")?;
    let (_home, api) = home_with_model(&d, &fake.url, "")?;
    let env = env_for(&api, &d);
    let pics = d.0.join("pictures");
    std::fs::create_dir_all(&pics).map_err(os)?;
    let photo = pics.join("sign.jpg");
    std::fs::write(&photo, fusion_images::fixtures::photo_jpeg()).map_err(os)?;
    let st = engine::open(&api.db_path())?;
    let got = fusion_resources::model::find_path(&st, &photo.to_string_lossy(), true)?;
    let id: i64 = pycompat::to_json(&got)["ref"]
        .as_str()
        .and_then(|s| s.strip_prefix('x'))
        .and_then(|s| s.parse().ok())
        .ok_or_else(|| fail("not added"))?;
    let r = CatalogueResources::new(st)
        .views(&[id])
        .map_err(fail)?
        .into_iter()
        .next()
        .ok_or_else(|| fail("no view"))?;
    let out = run_step(
        &*step("data.image_qa")?,
        &env,
        &r,
        json!({"dataset": "signs"}),
        Values::new(),
        &Kept::default(),
    )
    .await
    .map_err(|e| fail(e.message))?;
    let rows = examples_of(&out.values["examples"]).map_err(fail)?;
    assert_eq!(rows.len(), 1);
    assert_eq!(rows[0].row.output, "Red.");
    assert_eq!(out.derivatives[0].kind, "qa_image");
    Ok(())
}
