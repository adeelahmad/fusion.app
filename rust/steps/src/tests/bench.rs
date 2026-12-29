//! Benchmarks (ADR-083): the loop end to end with stand-in models: conversations simulated from the agent's design
//! (its tool answered from mock data) and targeted ones, experts' reviews (a weak reply sent to be improved, a good
//! one set aside), the reply written again from the feedback and approved, the judge calibrated against the experts,
//! the pools split and exported (the benchmark also as an eval set), the agent run against the references (once),
//! and the `bench.run` node reading the same report. Plus the arithmetic alone: kappa, agreement, the split,
//! trajectories, coverage.

use std::collections::BTreeMap;
use std::sync::Arc;

use fusion_config::Result;
use fusion_flow::step::{Step, Values};
use serde_json::{Value, json};

use super::data::sse;
use super::fake::{Answer, Fake, Got, Script};
use super::llm::{home_with_model, recording};
use super::{Kept, dir, env_for, fail, model_turn_blocking, os, run_step};
use crate::bench::{self, Bench, Criterion, Item, Review, Turn, agent, api};

fn between<'a>(text: &'a str, start: &str, end: &[&str]) -> &'a str {
    let rest = text.split(start).nth(1).unwrap_or("");
    let mut cut = rest.len();
    for e in end {
        if let Some(i) = rest.find(e) {
            cut = cut.min(i);
        }
    }
    &rest[..cut]
}

/// Plays every part by the system prompt: the goal writer, the customer, the tool, the judge and the agent (weak at
/// first: it looks the order up but doesn't say what it found; told the expert's feedback, it does).
fn bench_model() -> Script {
    Arc::new(|g: &Got| {
        if g.path.ends_with("/api/show") {
            return Answer::json(200, &json!({"parameters": "num_ctx 8192"}));
        }
        let body = g.json();
        let msgs = body["messages"].as_array().cloned().unwrap_or_default();
        let system = msgs
            .first()
            .and_then(|m| m["content"].as_str())
            .unwrap_or("")
            .to_string();
        let last = msgs
            .last()
            .and_then(|m| m["content"].as_str())
            .unwrap_or("")
            .to_string();
        let answer = if system.contains("You design test cases") {
            json!({"goals": [
                {"persona": "a patient retiree", "goal": "find out where order 42 is", "capability": "order_status"},
                {"persona": "a busy nurse", "goal": "check order 43", "capability": "order_status"},
                {"persona": "a third one", "goal": "never used", "capability": ""}
            ]})
            .to_string()
        } else if system.contains("role-playing a customer") {
            // the agent's replies come to the customer as "user" messages after the opening one
            let replied = msgs.iter().filter(|m| m["role"] == "user").count() > 1;
            if replied {
                "[DONE]".into()
            } else {
                "Hi, where is my order 42?".into()
            }
        } else if system.contains("test sandbox standing in for the tool") {
            json!({"status": "shipped", "id": 42}).to_string()
        } else if system.contains("You are an expert reviewer") {
            let user = last.clone();
            let reply = between(
                &user,
                "The agent's last reply (with its tool calls):\n",
                &["\n\nA reply experts approved", "\n\nGive a few words"],
            );
            let good = reply.contains("has shipped");
            let mut v = json!({"labels": {"desired": if good {"yes"} else {"no"},
                                          "completed": if good {"yes"} else {"no"}, "critical": "no"},
                               "reasons": {"desired": "said it or not"}});
            if user.contains("Also answer `reference`") {
                v["reference"] = json!(if good { "yes" } else { "no" });
            }
            v.to_string()
        } else if last.starts_with("RESULT of order_status") {
            if system.contains("An expert reviewed an earlier reply") {
                "Your order 42 has shipped and is on its way.".into()
            } else {
                "I looked it up.".into()
            }
        } else {
            "CALL order_status {\"id\": 42}".into()
        };
        sse(&answer, body["model"].as_str().unwrap_or("fake-1"))
    })
}

fn call(
    api: &Arc<fusion_reads::api::Api>,
    route: &str,
    params: &[(&str, &str)],
    body: Value,
) -> (u16, Value) {
    let req = fusion_reads::api::Request {
        method: route.split(' ').next().unwrap_or("GET").to_string(),
        params: params
            .iter()
            .map(|(k, v)| ((*k).to_string(), (*v).to_string()))
            .collect(),
        body: if body.is_null() {
            Vec::new()
        } else {
            body.to_string().into_bytes()
        },
        ..fusion_reads::api::Request::default()
    };
    let reply = match api::route(api, route, &req) {
        Some(Ok(r)) => r,
        Some(Err(e)) => fusion_reads::api::failure(&e, ""),
        None => return (404, Value::Null),
    };
    let json = match &reply {
        fusion_reads::api::Reply::Json { body, .. } => pycompat::to_json(body),
        _ => Value::Null,
    };
    (reply.status(), json)
}

fn labels(desired: &str, completed: &str, critical: &str) -> Value {
    json!({"desired": desired, "completed": completed, "critical": critical})
}

#[test]
fn the_loop_prepare_enrich_use_improve() -> Result<()> {
    let _turn = model_turn_blocking();
    let model = Fake::start(bench_model());
    let d = dir("bench")?;
    let (home, api) = home_with_model(&d, &model.url, "")?;

    // a benchmark for an order-status agent with one tool and its mock data
    let (s, made) = call(
        &api,
        "POST /api/bench",
        &[],
        json!({"title": "Order desk", "agent": {"system": "You help customers with their orders.",
               "tools": [{"name": "order_status", "description": "an order's status by id"}],
               "mock_data": "order 42: shipped"}}),
    );
    assert_eq!(s, 200, "{made}");
    let slug = made["bench"]["slug"].as_str().unwrap_or("").to_string();
    assert_eq!(slug, "order-desk");
    let b = bench::load(&home, &slug)?;
    assert_eq!(b.criteria.len(), 3);
    // a guide with a four-way question is refused (hard to agree on)
    let (s, _) = call(
        &api,
        "POST /api/bench/{slug}",
        &[("slug", &slug)],
        json!({"criteria": [{"key": "tone", "question": "Tone?", "options": ["a", "b", "c", "d"], "pass": "a"}]}),
    );
    assert_eq!(s, 400);

    // Prepare: two simulated conversations (the goal writer offered three: two asked), two targeted ones
    let none = || false;
    let quiet = |_: &str| {};
    let sim = api::run_job(
        &api,
        &b,
        "simulate",
        &json!({"count": 2, "max_turns": 3}),
        &quiet,
        &none,
        None,
    )
    .map_err(|e| fail(e.message))?;
    assert_eq!(sim["made"], json!(2), "{sim}");
    assert!(sim["tokens"].as_f64().is_some_and(|t| t > 0.0));
    let tgt = api::run_job(
        &api,
        &b,
        "targeted",
        &json!({"count": 2, "category": "advice", "max_turns": 2}),
        &quiet,
        &none,
        None,
    )
    .map_err(|e| fail(e.message))?;
    assert_eq!(tgt["made"], json!(2), "{tgt}");
    // and one real conversation, masked on the way in
    let (s, imp) = call(
        &api,
        "POST /api/bench/{slug}/import",
        &[("slug", &slug)],
        json!({"conversations": [
            {"turns": [{"role": "user", "content": "I'm jane@example.com, where's my parcel?"},
                       {"role": "assistant", "content": "Let me check."}]},
            {"turns": [{"role": "user", "content": "no reply here"}]}]}),
    );
    assert_eq!(s, 200, "{imp}");
    assert_eq!(
        (imp["added"].clone(), imp["skipped"].clone()),
        (json!(1), json!(1))
    );
    let items = bench::items(&home, &slug)?;
    assert_eq!(items.len(), 5);
    let real = items
        .iter()
        .find(|i| i.source == "real")
        .ok_or_else(|| fail("no real item"))?;
    assert!(
        !real.turns[0].content.contains("jane@example.com"),
        "{:?}",
        real.turns
    );
    assert!(real.masked >= 1);
    let simulated: Vec<&Item> = items.iter().filter(|i| i.source == "simulated").collect();
    let roles: Vec<&str> = simulated[0].turns.iter().map(|t| t.role.as_str()).collect();
    assert_eq!(roles, ["user", "tool_call", "tool", "assistant"]);
    assert_eq!(
        simulated[0].turns[2].content,
        json!({"status": "shipped", "id": 42}).to_string()
    );
    assert!(
        items
            .iter()
            .filter(|i| i.source == "targeted")
            .all(|i| i.category == "advice")
    );
    let (a, c) = (simulated[0].id.clone(), simulated[1].id.clone());

    // Enrich: two experts find the first reply weak (agreeing); the second is (wrongly) rated good: a reference
    let review = |id: &str, who: &str, l: Value, fb: &str| {
        call(
            &api,
            "POST /api/bench/{slug}/review",
            &[("slug", &slug)],
            json!({"item": id, "annotator": who, "labels": l, "feedback": fb}),
        )
    };
    let (s, r) = review(
        &a,
        "ann",
        labels("no", "no", "no"),
        "Say what the lookup found: it has shipped.",
    );
    assert_eq!((s, r["state"].clone()), (200, json!("to_improve")), "{r}");
    let (_, r) = review(&a, "bob", labels("no", "partly", "no"), "");
    assert_eq!(r["state"], json!("to_improve"));
    let (_, r) = review(&c, "ann", labels("yes", "yes", "no"), "");
    assert_eq!(r["state"], json!("good"));
    // an answer outside the guide is refused
    let (s, _) = review(&c, "ann", labels("maybe", "yes", "no"), "");
    assert_eq!(s, 400);

    // Improve: the weak reply written again from the feedback, back for review, then approved
    let imp = api::run_job(&api, &b, "improve", &json!({}), &quiet, &none, None)
        .map_err(|e| fail(e.message))?;
    assert_eq!(imp["regenerated"], json!(1), "{imp}");
    let it = bench::items(&home, &slug)?
        .into_iter()
        .find(|i| i.id == a)
        .ok_or_else(|| fail("gone"))?;
    assert_eq!(it.state(), bench::State::ToReview);
    assert!(bench::answer(&it.candidates[0].turns).contains("has shipped"));
    assert_eq!(bench::trajectory(&it.candidates[0].turns), ["order_status"]);
    let (_, r) = review(&a, "ann", labels("yes", "yes", "no"), "");
    assert_eq!(r["state"], json!("good"));
    assert_eq!(r["item"]["reference"]["target"], json!(1));

    // Use (calibrate): the judge labels the two reviewed originals; it agrees on the first, not the second
    let j = api::run_job(&api, &b, "judge", &json!({}), &quiet, &none, None)
        .map_err(|e| fail(e.message))?;
    assert_eq!(j["judged"], json!(2), "{j}");
    let cal = &j["calibration"];
    assert_eq!(cal["compared"], json!(2), "{cal}");
    assert_eq!(cal["criteria"]["desired"]["agreement"], json!(0.5));
    assert_eq!(cal["trusted"], json!(false));
    // asked again: nothing left to judge with this guide
    let again = api::run_job(&api, &b, "judge", &json!({}), &quiet, &none, None)
        .map_err(|e| fail(e.message))?;
    assert_eq!(again["judged"], json!(0));
    let (_, detail) = call(
        &api,
        "GET /api/bench/{slug}",
        &[("slug", &slug)],
        Value::Null,
    );
    assert_eq!(
        detail["agreement"]["criteria"]["desired"]["kappa"],
        json!(1.0),
        "{}",
        detail["agreement"]
    );
    assert_eq!(
        detail["agreement"]["criteria"]["completed"]["agreement"],
        json!(0.0)
    );
    assert_eq!(detail["summary"]["states"]["good"], json!(2));
    assert_eq!(detail["summary"]["references"], json!(2));

    // the split: both reviewed items can benchmark; all held out; the unreviewed ones left out
    let (s, sp) = call(
        &api,
        "POST /api/bench/{slug}/split",
        &[("slug", &slug)],
        json!({"calibration_share": 0.0, "heldout_share": 1.0}),
    );
    assert_eq!(s, 200, "{sp}");
    assert_eq!(sp["counts"]["benchmark_heldout"], json!(2), "{sp}");
    assert_eq!(sp["counts"]["left_out"], json!(3));
    let set_id = sp["files"]["eval_set_heldout"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert!(set_id.starts_with("bench-order-desk-heldout-"), "{sp}");
    assert!(
        crate::evals::sets(&home)
            .iter()
            .any(|s| s["id"] == set_id.as_str())
    );
    let exported = fusion_crypt::door::read_to_string(
        home.join("evals/bench/order-desk/exports/benchmark-heldout.jsonl"),
    )
    .map_err(os)?;
    assert_eq!(exported.lines().count(), 2);

    // Use (benchmark): the agent as it is answers weakly: none good, but it calls the right tool
    let before = model.requests().len();
    let run = api::run_job(
        &api,
        &b,
        "run",
        &json!({"portion": "heldout", "label": "v1"}),
        &quiet,
        &none,
        None,
    )
    .map_err(|e| fail(e.message))?;
    assert_eq!(run["items"], json!(2), "{run}");
    assert_eq!(run["good"], json!(0.0));
    assert_eq!(run["trajectory"], json!(1.0));
    assert_eq!(run["matches_reference"], json!(0.0));
    assert_eq!(run["judge_trusted"], json!(false));
    let calls = model.requests().len() - before;
    assert!(calls > 0);
    // the bench.run node in a flow reads the same report: no more calls
    let env = env_for(&api, &d);
    let r2 = recording(&api, 2)?;
    let rt = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .map_err(os)?;
    let node: Arc<dyn Step> = crate::bench::nodes::steps()
        .into_iter()
        .find(|s| s.spec().kind == "bench.run")
        .ok_or_else(|| fail("no bench.run"))?;
    let out = rt
        .block_on(run_step(
            &*node,
            &env,
            &r2,
            json!({"bench": slug, "label": "v1"}),
            Values::new(),
            &Kept::default(),
        ))
        .map_err(|e| fail(e.message))?;
    assert_eq!(out.values["good"], json!(0.0));
    assert_eq!(out.values["summary"]["key"], run["key"]);
    assert_eq!(model.requests().len() - before, calls);
    let (s, rep) = call(
        &api,
        "GET /api/bench/{slug}/runs/{key}",
        &[("slug", &slug), ("key", run["key"].as_str().unwrap_or(""))],
        Value::Null,
    );
    assert_eq!(s, 200);
    assert_eq!(rep["examples"].as_array().map(Vec::len), Some(2));
    Ok(())
}

#[test]
fn kappa_and_agreement() {
    let p = |v: &[(&str, &str)]| -> Vec<(String, String)> {
        v.iter()
            .map(|(a, b)| ((*a).to_string(), (*b).to_string()))
            .collect()
    };
    assert_eq!(bench::kappa(&[]), None);
    assert_eq!(bench::kappa(&p(&[("yes", "yes"), ("no", "no")])), Some(1.0));
    // agreement no better than chance
    assert_eq!(
        bench::kappa(&p(&[
            ("yes", "yes"),
            ("yes", "no"),
            ("no", "yes"),
            ("no", "no")
        ])),
        Some(0.0)
    );
    // a textbook case: 20 yes/yes, 5 yes/no, 10 no/yes, 15 no/no -> 0.4
    let mut v = Vec::new();
    v.extend(std::iter::repeat_n(("yes", "yes"), 20));
    v.extend(std::iter::repeat_n(("yes", "no"), 5));
    v.extend(std::iter::repeat_n(("no", "yes"), 10));
    v.extend(std::iter::repeat_n(("no", "no"), 15));
    let k = bench::kappa(&p(&v)).unwrap_or(f64::NAN);
    assert!((k - 0.4).abs() < 1e-9, "{k}");
    // both always the same single label: perfect
    assert_eq!(bench::kappa(&p(&[("no", "no"), ("no", "no")])), Some(1.0));
}

fn item(id: &str, reviews: &[(&str, usize, &str)], reference: bool) -> Item {
    Item {
        id: id.into(),
        source: "simulated".into(),
        turns: vec![Turn::new("user", "hi"), Turn::new("assistant", "hello")],
        reviews: reviews
            .iter()
            .map(|(who, target, desired)| Review {
                annotator: (*who).into(),
                target: *target,
                labels: BTreeMap::from([("desired".to_string(), (*desired).to_string())]),
                feedback: String::new(),
                at: 1.0,
            })
            .collect(),
        reference: reference.then(bench::Reference::default),
        ..Item::default()
    }
}

#[test]
fn states_splits_and_trajectories() {
    let crit = vec![Criterion {
        key: "desired".into(),
        question: "Good?".into(),
        options: vec!["yes".into(), "no".into()],
        pass: "yes".into(),
        definition: String::new(),
        gate: true,
    }];
    assert!(bench::check_criteria(&crit).is_ok());
    let mut dup = crit.clone();
    dup.push(crit[0].clone());
    assert!(bench::check_criteria(&dup).is_err());
    let mut it = item("a", &[], false);
    assert_eq!(it.state(), bench::State::ToReview);
    let b = Bench {
        criteria: crit.clone(),
        ..serde_json::from_value::<Bench>(json!({"slug": "x", "title": "X"}))
            .unwrap_or_else(|_| unreachable!())
    };
    let r = |d: &str| Review {
        annotator: "ann".into(),
        target: 0,
        labels: BTreeMap::from([("desired".to_string(), d.to_string())]),
        feedback: "be clearer".into(),
        at: 0.0,
    };
    assert!(matches!(
        bench::review(&b, &mut it, r("no")),
        Ok(bench::State::ToImprove)
    ));
    // the same reviewer again replaces their labels
    assert!(matches!(
        bench::review(&b, &mut it, r("yes")),
        Ok(bench::State::Good)
    ));
    assert_eq!(it.reviews.len(), 1);
    assert_eq!(it.reference.as_ref().map(|r| r.turns.len()), Some(1));
    // majority of experts; ties to the earliest
    let m = item(
        "m",
        &[("a", 0, "no"), ("b", 0, "yes"), ("c", 0, "yes")],
        false,
    );
    assert_eq!(m.expert_labels(0)["desired"], "yes");
    let t = item("t", &[("a", 0, "no"), ("b", 0, "yes")], false);
    assert_eq!(t.expert_labels(0)["desired"], "no");

    // the split is the same each time, and puts items only where they can serve
    let mut items: Vec<Item> = (0..40)
        .map(|i| item(&format!("i{i}"), &[("a", 0, "yes")], i % 2 == 0))
        .collect();
    items.push(item("bare", &[], false));
    let first = bench::split(&mut items, 0.5, 0.3, "s");
    let pools: Vec<(String, String)> = items
        .iter()
        .map(|i| (i.pool.clone(), i.portion.clone()))
        .collect();
    let second = bench::split(&mut items, 0.5, 0.3, "s");
    assert_eq!(first, second);
    assert_eq!(
        pools,
        items
            .iter()
            .map(|i| (i.pool.clone(), i.portion.clone()))
            .collect::<Vec<_>>()
    );
    assert!(
        items
            .iter()
            .filter(|i| i.reference.is_none() && i.id != "bare")
            .all(|i| i.pool == "calibration")
    );
    assert!(items.iter().any(|i| i.pool == "benchmark"));
    assert_eq!(first["left_out"], json!(1));
    assert!(
        items.iter().any(|i| i.portion == "heldout") && items.iter().any(|i| i.portion == "dev")
    );

    let s = |v: &[&str]| v.iter().map(|x| (*x).to_string()).collect::<Vec<_>>();
    assert_eq!(bench::trajectory_match(&[], &[]), 1.0);
    assert_eq!(
        bench::trajectory_match(&s(&["a", "b"]), &s(&["a", "b"])),
        1.0
    );
    assert_eq!(bench::trajectory_match(&s(&["a"]), &s(&["a", "b"])), 0.5);
    assert_eq!(
        bench::trajectory_match(&s(&["b", "a"]), &s(&["a", "b"])),
        0.5
    );
    assert_eq!(
        agent::parse_call("CALL order_status {\"id\": 4}"),
        Some(("order_status".into(), json!({"id": 4})))
    );
    assert_eq!(agent::parse_call("Your order has shipped."), None);
    assert_eq!(bench::slug_of("  Order desk: v2!"), "order-desk-v2");
}

#[test]
fn coverage_of_synthetic_against_real() {
    let msgs: Vec<(String, String)> = vec![
        ("r1".into(), "real".into()),
        ("r2".into(), "real".into()),
        ("s1".into(), "simulated".into()),
        ("s2".into(), "simulated".into()),
    ];
    let vs = vec![
        vec![1.0, 0.0, 0.0],
        vec![0.9, 0.1, 0.0],
        vec![1.0, 0.05, 0.0],
        vec![0.0, 0.0, 1.0],
    ];
    let c = bench::coverage(&msgs, &vs, 0.8);
    assert_eq!(c["real"], json!(2));
    let sim = &c["sources"]["simulated"];
    assert_eq!(sim["n"], json!(2));
    // one sits on top of a real message, the other is new ground
    assert_eq!(sim["far_share"], json!(0.5));
    assert!(
        sim["nearest"]["mean"]
            .as_f64()
            .is_some_and(|m| m > 0.4 && m < 0.6),
        "{sim}"
    );
    let points = c["points"].as_array().cloned().unwrap_or_default();
    assert_eq!(points.len(), 4);
    // the far message lands away from the others on the picture
    let xy = |i: usize| {
        (
            points[i]["x"].as_f64().unwrap_or(0.0),
            points[i]["y"].as_f64().unwrap_or(0.0),
        )
    };
    let d = |a: (f64, f64), b: (f64, f64)| ((a.0 - b.0).powi(2) + (a.1 - b.1).powi(2)).sqrt();
    assert!(d(xy(3), xy(0)) > d(xy(2), xy(0)) * 3.0);
    // the same vectors, the same picture
    assert_eq!(bench::coverage(&msgs, &vs, 0.8)["points"], c["points"]);
}
