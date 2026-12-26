//! Evals: a frozen version's test rows carved into a fixed set (made once, the same set asked again; a draft
//! waits for the freeze), then a base and a fine-tuned model (stand-ins) asked the set and scored, with a judge; the
//! report made once and read back by the next item.

use std::sync::Arc;

use fusion_config::Result;
use fusion_datasets::rows::{At, Example, Row, Trace};
use fusion_datasets::store::{self, Freeze, Origin};
use fusion_flow::step::{Step, Values};
use serde_json::{Value, json};

use super::data::sse;
use super::fake::{Answer, Fake, Got, Script};
use super::llm::{home_with_model, recording};
use super::{Kept, dir, env_for, fail, model_turn_blocking, os, run_step};
use crate::evals;

fn step(kind: &str) -> Result<Arc<dyn Step>> {
    evals::steps()
        .into_iter()
        .find(|s| s.spec().kind == kind)
        .ok_or_else(|| fail(format!("no step {kind}")))
}

/// The base doesn't know; `ft:tuned` says the answer; the judge picks the answer naming the restart script.
fn eval_model() -> Script {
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
        let answer = if last.contains("Which answer to the question is better") {
            let a = last.split("Answer A:\n").nth(1).unwrap_or("");
            let a = a.split("Answer B:").next().unwrap_or("");
            let better = if a.contains("restart script") {
                "A"
            } else {
                "B"
            };
            json!({"better": better, "reason": "names the script"}).to_string()
        } else if model == "ft:tuned" {
            let n = last
                .trim_end_matches('?')
                .rsplit(' ')
                .next()
                .unwrap_or("")
                .to_string();
            format!("Run the restart script for service {n}.")
        } else {
            "I don't know.".to_string()
        };
        sse(&answer, &model)
    })
}

/// Version 1 of `work-tech-qa`, 12 train rows, 2 validation, 6 test (one of them a train question again).
fn stage(api: &fusion_reads::api::Api) -> Result<store::Version> {
    let st = api.store()?;
    let st = &*st;
    let mut ex = Vec::new();
    for i in 0..20 {
        let split = match i {
            0..12 => "train",
            12..14 => "validation",
            _ => "test",
        };
        // the last test row asks a training question again, written a little differently (the dataset keeps it as a
        // row of its own): left out of the set
        let question = if i == 19 {
            "how do I restart service 3".to_string()
        } else {
            format!("How do I restart service {i}?")
        };
        let q = if i == 19 { 3 } else { i };
        let mut e = Example::new(
            Row::new(
                "qa",
                question,
                format!("Run the restart script for service {q}."),
            ),
            At::default(),
            Trace::default(),
            Some("work-tech-qa".into()),
        );
        e.split = Some(split.into());
        ex.push(e);
    }
    let resource = fusion_resources::model::for_media(st, 2)?;
    let origin = Origin {
        resource_id: resource,
        media_id: Some(2),
        run: None,
        flow: None,
    };
    store::stage(st, "work-tech-qa", &ex, &origin, store::KEPT)?;
    let d = store::find(st, "work-tech-qa")?.ok_or_else(|| fail("no dataset"))?;
    store::version(st, d.id, 1)?.ok_or_else(|| fail("no v1"))
}

#[test]
fn an_eval_set_is_carved_and_base_and_tuned_compared() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(eval_model());
    let d = dir("evals")?;
    let (home, api) = home_with_model(&d, &model.url, "")?;
    let env = env_for(&api, &d);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let r2 = recording(&api, 2)?;
    let v1 = stage(&api)?;
    let set = step("eval.set")?;
    let params = json!({"dataset": "work-tech-qa"});
    // a draft: the set waits for the freeze
    let waiting = rt.block_on(run_step(
        &*set,
        &env,
        &r2,
        params.clone(),
        Values::new(),
        &Kept::default(),
    ));
    assert!(waiting.is_err_and(|e| e.kind == "waiting to be frozen"));
    let st = api.store()?;
    assert!(matches!(
        store::freeze(&st, &v1, false)?,
        Freeze::Frozen { .. }
    ));
    let s = rt
        .block_on(run_step(
            &*set,
            &env,
            &r2,
            params.clone(),
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let made = s.values["set"].clone();
    assert_eq!(made["rows"], json!(5), "{made}");
    assert_eq!(made["left_out"]["in_train"], json!(1));
    assert_eq!(
        (made["version"].clone(), made["split"].clone()),
        (json!(1), json!("test"))
    );
    let again = rt
        .block_on(run_step(
            &*set,
            &env,
            &r2,
            params,
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(again.values["set"]["digest"], made["digest"]);

    // no fine-tuned model yet: said plainly
    let compare = step("eval.compare")?;
    let inputs = Values::from([("set".to_string(), made.clone())]);
    let none = rt.block_on(run_step(
        &*compare,
        &env,
        &r2,
        json!({}),
        inputs.clone(),
        &Kept::default(),
    ));
    assert!(none.is_err_and(|e| e.kind == "no tuned model"));
    // the newest done fine-tune of the dataset is found by itself
    let run = home.join("tune").join("chat").join("work-tech-qa-1");
    std::fs::create_dir_all(&run).map_err(os)?;
    std::fs::write(
        run.join("run.json"),
        json!({"dataset": "work-tech-qa", "state": "done", "model": "ft:tuned", "created": 1.0})
            .to_string(),
    )
    .map_err(os)?;
    assert_eq!(
        evals::latest_tuned(&home, "work-tech-qa").as_deref(),
        Some("ft:tuned")
    );
    let before = model.requests().len();
    let c = rt
        .block_on(run_step(
            &*compare,
            &env,
            &r2,
            json!({"judge": true}),
            inputs.clone(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let report = c.values["report"].clone();
    assert_eq!(report["rows"], json!(5));
    assert_eq!(report["tuned"]["model"], json!("ft:tuned"));
    assert_eq!(report["tuned"]["exact"], json!(1.0));
    assert_eq!(report["base"]["exact"], json!(0.0));
    assert_eq!(report["judge"]["tuned_wins"], json!(5), "{report}");
    assert_eq!(c.values["better"], json!("tuned"));
    assert!(c.cost.is_some_and(|t| t > 0.0));
    let file = report["file"].as_str().unwrap_or("").to_string();
    assert!(std::path::Path::new(&file).is_file());
    let calls = model.requests().len() - before;
    // the next item: the same report, no model calls
    let c2 = rt
        .block_on(run_step(
            &*compare,
            &env,
            &r2,
            json!({"judge": true}),
            inputs,
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(c2.values["report"]["key"], report["key"]);
    assert_eq!(model.requests().len() - before, calls);
    let _: Value = report;
    Ok(())
}

#[test]
fn word_overlap_and_the_verdict() {
    assert!((evals::f1("Run the script", "run the restart script") - 0.857).abs() < 0.001);
    assert_eq!(evals::f1("", "x"), 0.0);
    assert!(evals::exact("Run it!", "run it"));
    let b = json!({"f1": 0.5});
    let t = json!({"f1": 0.505});
    assert_eq!(evals::better(&b, &t, &Value::Null), "tie");
    assert_eq!(
        evals::better(&b, &t, &json!({"tuned_wins": 1, "base_wins": 3})),
        "base"
    );
}

#[test]
fn each_kind_of_question_is_scored_by_its_own_rule() -> Result<()> {
    use crate::makedata::{EVAL_TYPES, asked_as, eval_row};
    let all: Vec<String> = EVAL_TYPES.iter().map(|t| (*t).to_string()).collect();
    let ask = |q: Value| {
        eval_row(&q, &all)
            .map(|(i, o, _)| (i, o))
            .ok_or_else(|| fail("the question doesn't hold up"))
    };
    let tf =
        ask(json!({"type": "true_false", "question": "Lahore is in Punjab.", "answer": true}))?;
    let one = ask(
        json!({"type": "single_choice", "question": "Capital of France?\nA. is not a choice",
               "choices": ["Rome", "Paris", "Berlin", "Bern"], "answer": "B"}),
    )?;
    let many = ask(
        json!({"type": "multiple_choice", "question": "Which are primes?",
               "choices": ["two", "four", "five", "six"], "answer": ["A", "C"]}),
    )?;
    let short =
        ask(json!({"type": "short_answer", "question": "Who called?", "answer": "Sara Khan"}))?;
    let open = ask(json!({"type": "open", "question": "Why?", "answer": "The road was closed."}))?;
    // the kind and the choices are read back from the question as it's asked
    assert_eq!(asked_as(&tf.0), ("true_false", vec![]));
    let (kind, choices) = asked_as(&one.0);
    assert_eq!((kind, choices.len()), ("single_choice", 4), "{choices:?}");
    assert_eq!(choices[1], "Paris");
    assert_eq!(asked_as(&many.0).0, "multiple_choice");
    assert_eq!(asked_as(&short.0).0, "short_answer");
    assert_eq!(asked_as(&open.0).0, "open");

    let right = |q: &(String, String), a: &str| evals::score(&q.0, a, &q.1).0;
    for a in [
        "true",
        "True.",
        "That's true",
        "True, it isn't false",
        "It is not false",
    ] {
        assert!(right(&tf, a), "{a}");
    }
    for a in [
        "false",
        "False, it's not in Punjab",
        "not true",
        "I don't know",
        "true or false",
    ] {
        // "true or false" starts with true: the one answer here that a model could game
        assert_eq!(right(&tf, a), a == "true or false", "{a}");
    }
    for a in [
        "B",
        "b",
        "(B)",
        "**B**",
        "B. Paris",
        "The answer is B",
        "The answer is B because A is wrong",
        "A good question. The answer: B) Paris",
        "I'd go with B",
        "Paris",
        "It's Paris, of course.",
        "B\n\nA. Rome is in Italy.",
        "A. Rome\nB. Paris\nAnswer: B",
    ] {
        assert!(right(&one, a), "{a}");
    }
    for a in [
        "A",
        "C. Berlin",
        "Rome or Paris",
        "",
        "A and B",
        "E",
        "No idea",
    ] {
        assert!(!right(&one, a), "{a}");
    }
    for a in [
        "A, C",
        "C and A",
        "a,c",
        "A. two\nC. five",
        "The answers are A and C.",
    ] {
        assert!(right(&many, a), "{a}");
    }
    let (ok, close) = evals::score(&many.0, "A", &many.1);
    assert!(!ok && (close - 2.0 / 3.0).abs() < 1e-9, "{close}");
    assert!(!right(&many, "A, B, C"));
    assert!(right(&short, "sara khan.") && !right(&short, "Sara"));
    assert!(evals::score(&short.0, "Sara", &short.1).1 > 0.6);
    assert!(evals::score(&open.0, "Because the road was closed", &open.1).1 > 0.8);
    Ok(())
}

/// Typed questions compared: a chatty base is right where an exact match said it wasn't, and the report has a line
/// for each kind.
#[test]
fn a_comparison_has_a_line_for_each_kind() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(Arc::new(|g: &Got| {
        if g.path.ends_with("/api/show") {
            return Answer::json(200, &json!({"parameters": "num_ctx 8192"}));
        }
        let body = g.json();
        let model = body["model"].as_str().unwrap_or("").to_string();
        let q = body["messages"]
            .as_array()
            .and_then(|m| m.last())
            .and_then(|x| x["content"].as_str())
            .unwrap_or("")
            .to_string();
        let tuned = model == "ft:tuned";
        let answer = if q.starts_with("True or false") {
            "That is true."
        } else if q.contains("right choice.") {
            if tuned { "B" } else { "The answer is A." }
        } else if tuned {
            "Sara Khan"
        } else {
            "Khan"
        };
        sse(answer, &model)
    }));
    let d = dir("evals-types")?;
    let (home, api) = home_with_model(&d, &model.url, "")?;
    let file = home.join("typed.jsonl");
    let rows = [
        json!({"id": "1", "input": "True or false: it rained.\nAnswer with true or false.", "output": "true", "kind": "eval"}),
        json!({"id": "2", "input": "Capital?\nA. Rome\nB. Paris\nC. Bern\nAnswer with the letter of the right choice.", "output": "B", "kind": "eval"}),
        json!({"id": "3", "input": "Who called?\nAnswer in a few words.", "output": "Sara Khan", "kind": "eval"}),
    ];
    let text: Vec<String> = rows.iter().map(Value::to_string).collect();
    std::fs::write(&file, text.join("\n")).map_err(os)?;
    let env = env_for(&api, &d);
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let r2 = recording(&api, 2)?;
    let set = json!({"id": "typed", "digest": "d1", "dataset": "typed", "version": 1, "split": "test",
                     "file": file.to_string_lossy()});
    let out = rt
        .block_on(run_step(
            &*step("eval.compare")?,
            &env,
            &r2,
            json!({"tuned_model": "ft:tuned"}),
            Values::from([("set".to_string(), set)]),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    let r = &out.values["report"];
    let line = |t: &str| {
        r["by_type"]
            .as_array()
            .into_iter()
            .flatten()
            .find(|x| x["type"] == t)
            .cloned()
            .unwrap_or_default()
    };
    assert_eq!(r["by_type"].as_array().map(Vec::len), Some(3), "{r}");
    assert_eq!(line("true_false")["base"]["exact"], json!(1.0), "{r}");
    assert_eq!(line("single_choice")["base"]["exact"], json!(0.0));
    assert_eq!(line("single_choice")["tuned"]["exact"], json!(1.0));
    assert_eq!(line("short_answer")["rows"], json!(1));
    assert!(line("short_answer")["base"]["f1"].as_f64() > Some(0.6));
    assert_eq!(r["examples"][0]["base_right"], json!(true));
    assert_eq!(r["better"], json!("tuned"));
    Ok(())
}
