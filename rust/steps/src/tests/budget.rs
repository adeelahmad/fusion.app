//! AI budgets as nodes (ADR-065): the maths node, the budget state and estimate, the check's branches, and an AI
//! prompt step held back by a budget (blocked on `budget`, or failed with `on_over: stop`) and written to the ledger
//! when it goes through.

use std::sync::Arc;

use chrono::TimeZone;
use fusion_config::Result;
use fusion_flow::step::{Step, Values};
use fusion_flow::{FailureClass, ResourceView};
use fusion_spend::{Budgets, EndpointPrice, OnOver, Prices};
use serde_json::{Map, Value, json};

use super::fake::Fake;
use super::llm::{home_with_model, model_server};
use super::{Kept, dir, env_for, fail, model_turn, run_step};
use crate::budget;

fn step(kind: &str) -> Result<Arc<dyn Step>> {
    crate::steps()
        .into_iter()
        .find(|s| s.spec().kind == kind)
        .ok_or_else(|| fail(format!("no step {kind}")))
}

fn doc(id: i64) -> ResourceView {
    ResourceView {
        id,
        kind: "document".into(),
        name: Some("notes.txt".into()),
        digest: Some(format!("{id:064}")),
        ..ResourceView::default()
    }
}

#[test]
fn maths_over_inputs_and_dates() {
    let at = chrono::Local
        .with_ymd_and_hms(2026, 12, 4, 9, 30, 0)
        .single()
        .unwrap_or_default();
    let mut given = Map::new();
    given.insert(
        "a".into(),
        json!({"remaining_month": 3.5, "days_left": 27, "limit_run": null}),
    );
    given.insert("b".into(), json!({"usd": 0.25, "paid": true}));
    given.insert("c".into(), json!(2));
    let e = |x: &str| budget::evaluate(x, &given, at);
    assert_eq!(
        e("remaining_month - usd > 0.5 && days_left > 3"),
        Ok(json!(true))
    );
    assert_eq!(e("a_remaining_month * c"), Ok(json!(7.0)));
    assert_eq!(e("paid == false || usd < 0.1"), Ok(json!(false)));
    // a budget not set is infinite
    assert_eq!(e("limit_run > 1000000"), Ok(json!(true)));
    assert_eq!(
        e("day_of_month == 4 && month_num == 12 && weekday == 5 && hour == 9"),
        Ok(json!(true))
    );
    assert_eq!(e("if(c > 1, \"big\", \"small\")"), Ok(json!("big")));
    assert!(e("nothing_here + 1").is_err());
}

#[tokio::test(flavor = "multi_thread", worker_threads = 2)]
async fn budgets_hold_back_paid_calls() -> Result<()> {
    let _turn = model_turn().await;
    let fake = Fake::start(model_server());
    let d = dir("budget-nodes")?;
    let (home, api) = home_with_model(&d, &fake.url, "")?;
    let spend = fusion_spend::install(&home).map_err(fail)?;
    let env = env_for(&api, &d);
    let kept = Kept::default();
    let r = doc(9);
    let text = Values::from([("text".to_string(), json!("Lahore ".repeat(700)))]);
    let ran = async |kind: &str, params: Value, inputs: Values| {
        let s = step(kind)?;
        Ok::<_, fusion_config::PyError>(run_step(&*s, &env, &r, params, inputs, &kept).await)
    };

    // the fake is a local Ollama: free, nothing held back, but written down
    let out = ran(
        "llm.prompt",
        json!({"prompt": "Sum up {text}"}),
        text.clone(),
    )
    .await?
    .map_err(|e| fail(e.to_string()))?;
    assert!(out.values["text"].as_str().is_some());
    let calls = spend.calls(10);
    assert_eq!(calls.len(), 1);
    assert_eq!(
        (calls[0]["paid"].clone(), calls[0]["node"].clone()),
        (json!(0), json!("n"))
    );
    assert_eq!(calls[0]["resource"], json!(9));

    // now say it's paid, $10 in and $30 out a million tokens, and give each item $0.001
    let mut p = Prices::default();
    p.endpoints.insert(
        "main".into(),
        EndpointPrice {
            paid: Some(true),
            input: Some(10.0),
            output: Some(30.0),
        },
    );
    spend.set_prices(&p).map_err(fail)?;
    let mut b = Budgets {
        item_usd: Some(0.001),
        ..Budgets::default()
    };
    spend.set_budgets(&b).map_err(fail)?;

    // the estimate says it doesn't fit, and the check sends the value on `over`
    let est = ran("budget.estimate", json!({}), text.clone())
        .await?
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        est.values["fits"],
        json!(false),
        "{}",
        est.values["estimate"]
    );
    assert_eq!(est.values["paid"], json!(true));
    assert!(est.values["usd"].as_f64().unwrap_or(0.0) > 0.001);
    let mut with_value = text.clone();
    with_value.insert("value".into(), json!("go"));
    let chk = ran("budget.check", json!({}), with_value.clone())
        .await?
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(
        (chk.values["ok"].clone(), chk.values["over"].clone()),
        (Value::Null, json!("go"))
    );
    assert!(chk.values["reason"].as_str().unwrap_or("").contains("item"));
    // a small given cost fits
    let mut small = with_value.clone();
    small.insert("usd".into(), json!(0.0001));
    let chk = ran("budget.check", json!({}), small)
        .await?
        .map_err(|e| fail(e.to_string()))?;
    assert_eq!(chk.values["ok"], json!("go"));

    // the prompt is held back before anything is sent: blocked on `budget`
    let before = fake.requests().len();
    let held = ran(
        "llm.prompt",
        json!({"prompt": "Sum up {text}"}),
        text.clone(),
    )
    .await?;
    let e = held.err().ok_or_else(|| fail("the call went through"))?;
    assert!(
        matches!(&e.class, FailureClass::Blocked { needs } if needs == "budget"),
        "{e:?}"
    );
    assert_eq!(fake.requests().len(), before);
    // with `stop` it fails instead
    b.on_over = OnOver::Stop;
    spend.set_budgets(&b).map_err(fail)?;
    let e = ran(
        "llm.prompt",
        json!({"prompt": "Sum up {text}"}),
        text.clone(),
    )
    .await?
    .err()
    .ok_or_else(|| fail("the call went through"))?;
    assert!(matches!(e.class, FailureClass::Permanent), "{e:?}");

    // a budget raised: it goes through and is counted, in USD
    b.item_usd = Some(1.0);
    spend.set_budgets(&b).map_err(fail)?;
    ran(
        "llm.prompt",
        json!({"prompt": "Sum up {text}"}),
        text.clone(),
    )
    .await?
    .map_err(|e| fail(e.to_string()))?;
    let calls = spend.calls(10);
    assert_eq!(calls.len(), 2);
    assert_eq!(calls[0]["paid"], json!(1));
    assert!(calls[0]["usd"].as_f64().unwrap_or(0.0) > 0.0);

    // the state node sees it
    let st = ran("budget.state", json!({}), Values::new())
        .await?
        .map_err(|e| fail(e.to_string()))?;
    assert!(st.values["spent_item"].as_f64().unwrap_or(0.0) > 0.0);
    assert!(st.values["remaining"].as_f64().unwrap_or(9.0) < 1.0);
    assert_eq!(st.values["state"]["limit_item"], json!(1.0));

    fusion_spend::uninstall();
    Ok(())
}
