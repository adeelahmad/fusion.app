//! Whole state machines run over a made-up host, the cases taken from AWS's Step Functions guide (each state's page,
//! input and output processing, error handling).

use std::collections::BTreeMap;
use std::sync::Mutex;
use std::time::Duration;

use fusion_states::run::{Execution, Host, Options, Outcome, Stop, TaskCall, TaskFault};
use fusion_states::{AslError, parse};
use serde_json::{Value, json};
use tokio_util::sync::CancellationToken;

#[derive(Default)]
struct Fake {
    calls: Mutex<BTreeMap<String, u64>>,
    saved: Mutex<Option<Value>>,
    saves: Mutex<u64>,
    /// cancelled when a `block` task starts (to stop the run there)
    on_block: Option<CancellationToken>,
    /// what s3:putObject was given
    puts: Mutex<Vec<Value>>,
}

impl Fake {
    fn calls(&self, state: &str) -> u64 {
        self.calls
            .lock()
            .map(|c| c.get(state).copied().unwrap_or(0))
            .unwrap_or(0)
    }
}

#[async_trait::async_trait]
impl Host for Fake {
    async fn task(&self, call: TaskCall, cancel: CancellationToken) -> Result<Value, TaskFault> {
        let n = {
            let mut c = self.calls.lock().map_err(|_| TaskFault::Cancelled)?;
            let e = c.entry(call.state.clone()).or_insert(0);
            *e += 1;
            *e
        };
        let i = &call.input;
        match call.resource.as_str() {
            "fusion:step:echo" => Ok(i.clone()),
            "arn:aws:states:::s3:getObject" => match i["Key"].as_str().unwrap_or("") {
                "rows.csv" => Ok(json!({"Body": "id,name\n1,ann\n2,bo\n3,cy\n4,di\n5,ed\n"})),
                "doc.json" => {
                    Ok(json!({"Body": "{\"data\": {\"list\": [{\"n\": 1}, {\"n\": 2}]}}"}))
                }
                "a.jsonl" => Ok(json!({"Body": "{\"n\": 10}\n{\"n\": 11}\n"})),
                "b.jsonl" => Ok(json!("{\"n\": 12}\n")),
                k => Err(TaskFault::Error(AslError::new(
                    "S3.NoSuchKey",
                    k.to_string(),
                ))),
            },
            "arn:aws:states:::s3:listObjectsV2" => match i["ContinuationToken"].as_str() {
                None => Ok(
                    json!({"Contents": [{"Key": "a.jsonl", "Size": 20, "ETag": "\"1\""}],
                    "IsTruncated": true, "NextContinuationToken": "p2"}),
                ),
                Some(_) => Ok(json!({"contents": [{"key": "b.jsonl", "size": 10, "e_tag": "2"}]})),
            },
            "arn:aws:states:::s3:putObject" => {
                self.puts
                    .lock()
                    .map_err(|_| TaskFault::Cancelled)?
                    .push(i.clone());
                Ok(json!({"ETag": "x"}))
            }
            "fusion:step:odd_fails" => {
                if i["n"].as_i64().unwrap_or(0) % 2 == 1 {
                    Err(TaskFault::Error(AslError::new(
                        "Odd",
                        format!("{} is odd", i["n"]),
                    )))
                } else {
                    Ok(json!({"even": i["n"]}))
                }
            }
            "fusion:step:timing.waitForTaskToken" => Ok(json!({
                "timeout": call.timeout.map(|t| t.as_secs_f64()),
                "heartbeat": call.heartbeat.map(|t| t.as_secs_f64()),
                "token": call.token == i["token"].as_str().unwrap_or_default()})),
            "fusion:step:add" => Ok(json!(
                i["a"].as_i64().unwrap_or(0) + i["b"].as_i64().unwrap_or(0)
            )),
            "fusion:step:fail" => Err(TaskFault::Error(AslError::new(
                i["error"].as_str().unwrap_or("Boom"),
                i["cause"].as_str().unwrap_or("it broke"),
            ))),
            "fusion:step:flaky" => {
                if n <= i["times"].as_u64().unwrap_or(1) {
                    Err(TaskFault::Error(AslError::new("Flaky", format!("try {n}"))))
                } else {
                    Ok(json!({"tries": n}))
                }
            }
            "fusion:step:slow" => {
                tokio::select! {
                    () = cancel.cancelled() => Err(TaskFault::Cancelled),
                    () = tokio::time::sleep(Duration::from_secs_f64(i["s"].as_f64().unwrap_or(1.0))) => Ok(json!("slept")),
                }
            }
            "fusion:step:block" => {
                if let Some(t) = &self.on_block {
                    t.cancel();
                }
                cancel.cancelled().await;
                Err(TaskFault::Cancelled)
            }
            other => Err(TaskFault::Error(AslError::new(
                "Unknown",
                other.to_string(),
            ))),
        }
    }

    fn save(&self, state: &Value) -> Result<(), String> {
        *self.saved.lock().map_err(|e| e.to_string())? = Some(state.clone());
        *self.saves.lock().map_err(|e| e.to_string())? += 1;
        Ok(())
    }
}

fn ok(_: &str) -> Result<(), String> {
    Ok(())
}

async fn run_with(host: &Fake, def: Value, input: Value, opts: Options) -> Result<Outcome, Stop> {
    let m = parse(&def, &ok).map_err(|e| Stop::Save(e.join("; ")))?;
    Execution::new(&m, host, input, None, opts)
        .run(CancellationToken::new())
        .await
}

async fn run(def: Value, input: Value) -> Result<Outcome, Stop> {
    run_with(&Fake::default(), def, input, Options::default()).await
}

fn succeeded(o: Result<Outcome, Stop>) -> Value {
    match o {
        Ok(Outcome::Succeeded(v)) => v,
        other => panic!("expected success, got {other:?}"),
    }
}

fn failed(o: Result<Outcome, Stop>) -> AslError {
    match o {
        Ok(Outcome::Failed(e)) => e,
        other => panic!("expected failure, got {other:?}"),
    }
}

#[tokio::test]
async fn pass_with_result_and_result_path() {
    // the Pass state page's example
    let out = succeeded(
        run(
            json!({"StartAt": "No-op", "States": {"No-op": {"Type": "Pass",
                "Result": {"x-datum": 0.381018, "y-datum": 622.2269926397355},
                "ResultPath": "$.coords", "Next": "End"}, "End": {"Type": "Succeed"}}}),
            json!({"georefOf": "Home"}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!({"georefOf": "Home", "coords": {"x-datum": 0.381018, "y-datum": 622.2269926397355}})
    );
}

#[tokio::test]
async fn task_input_and_output_processing() {
    // InputPath -> Parameters -> task -> ResultSelector -> ResultPath -> OutputPath
    let out = succeeded(
        run(
            json!({"StartAt": "Add", "States": {"Add": {"Type": "Task", "Resource": "fusion:step:echo",
                "InputPath": "$.numbers",
                "Parameters": {"a.$": "$.val1", "b.$": "$.val2", "who.$": "$$.State.Name", "n.$": "States.ArrayLength($.all)"},
                "ResultSelector": {"sum.$": "States.MathAdd($.a, $.b)", "who.$": "$.who", "n.$": "$.n"},
                "ResultPath": "$.result", "OutputPath": "$.result", "End": true}}}),
            json!({"comment": "x", "numbers": {"val1": 3, "val2": 4, "all": [1, 2]}}),
        )
        .await,
    );
    assert_eq!(out, json!({"sum": 7, "who": "Add", "n": 2}));
    // ResultPath null keeps the input; InputPath null hands {}
    let out = succeeded(
        run(
            json!({"StartAt": "T", "States": {"T": {"Type": "Task", "Resource": "fusion:step:echo",
                "InputPath": null, "ResultPath": null, "End": true}}}),
            json!({"keep": 1}),
        )
        .await,
    );
    assert_eq!(out, json!({"keep": 1}));
}

#[tokio::test]
async fn choice_routes_and_fails_when_nothing_matches() {
    let def = |default: bool| {
        let mut d = json!({"StartAt": "C", "States": {
            "C": {"Type": "Choice", "Choices": [
                {"Variable": "$.n", "NumericLessThan": 0, "Next": "Neg"},
                {"And": [{"Variable": "$.n", "NumericGreaterThanEquals": 10}, {"Variable": "$.kind", "StringEquals": "big"}], "Next": "Big"}]},
            "Neg": {"Type": "Pass", "Result": "negative", "End": true},
            "Big": {"Type": "Pass", "Result": "big", "End": true},
            "Other": {"Type": "Pass", "Result": "other", "End": true}}});
        if default {
            d["States"]["C"]["Default"] = json!("Other");
        }
        d
    };
    assert_eq!(
        succeeded(run(def(true), json!({"n": -1})).await),
        json!("negative")
    );
    assert_eq!(
        succeeded(run(def(true), json!({"n": 12, "kind": "big"})).await),
        json!("big")
    );
    assert_eq!(
        succeeded(run(def(true), json!({"n": 5})).await),
        json!("other")
    );
    let mut no_default = def(false);
    no_default["States"]["Other"]["Type"] = json!("Pass");
    // "Other" can't be reached without the Default, so leave it out
    if let Some(o) = no_default["States"].as_object_mut() {
        o.remove("Other");
    }
    assert_eq!(
        failed(run(no_default, json!({"n": 5})).await).error,
        "States.NoChoiceMatched"
    );
}

#[tokio::test(start_paused = true)]
async fn retry_backs_off_then_succeeds_and_gives_up() {
    let def = |times: u64, attempts: u64| {
        json!({"StartAt": "T", "States": {"T": {"Type": "Task", "Resource": "fusion:step:flaky",
            "Parameters": {"times": times},
            "Retry": [{"ErrorEquals": ["Other"], "MaxAttempts": 9},
                      {"ErrorEquals": ["States.ALL"], "IntervalSeconds": 1, "BackoffRate": 2.0, "MaxAttempts": attempts}],
            "End": true}}})
    };
    let host = Fake::default();
    let started = tokio::time::Instant::now();
    let out = succeeded(run_with(&host, def(2, 3), json!({}), Options::default()).await);
    assert_eq!(out, json!({"tries": 3}));
    // waits of 1 s then 2 s
    assert_eq!(started.elapsed().as_secs(), 3);
    let host = Fake::default();
    let e = failed(run_with(&host, def(5, 2), json!({}), Options::default()).await);
    assert_eq!((e.error.as_str(), host.calls("T")), ("Flaky", 3));
}

#[tokio::test]
async fn catch_routes_the_error_and_keeps_the_input() {
    let out = succeeded(
        run(
            json!({"StartAt": "T", "States": {
                "T": {"Type": "Task", "Resource": "fusion:step:fail", "Parameters": {"error": "CustomError", "cause": "nope"},
                      "Catch": [{"ErrorEquals": ["Other"], "Next": "Wrong"},
                                {"ErrorEquals": ["CustomError"], "ResultPath": "$.error", "Next": "Recover",
                                 "Assign": {"lastError.$": "$.Error"}}],
                      "End": true},
                "Wrong": {"Type": "Fail", "Error": "Wrong"},
                "Recover": {"Type": "Pass", "Parameters": {"input.$": "$", "seen.$": "$lastError"}, "End": true}}}),
            json!({"order": 7}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!({"input": {"order": 7, "error": {"Error": "CustomError", "Cause": "nope"}}, "seen": "CustomError"})
    );
}

#[tokio::test]
async fn a_loop_polls_until_done() {
    // a cycle, which fusion-flow's DAG can't have: count up with a variable until 5
    let out = succeeded(
        run(
            json!({"StartAt": "Init", "States": {
                "Init": {"Type": "Pass", "Assign": {"i": 0}, "Next": "Check"},
                "Check": {"Type": "Choice", "Choices": [{"Variable": "$i", "NumericGreaterThanEquals": 5, "Next": "Done"}],
                          "Default": "Step"},
                "Step": {"Type": "Task", "Resource": "fusion:step:add", "Parameters": {"a.$": "$i", "b": 1},
                         "Assign": {"i.$": "$"}, "Next": "Check"},
                "Done": {"Type": "Pass", "Parameters": {"count.$": "$i"}, "End": true}}}),
            json!({}),
        )
        .await,
    );
    assert_eq!(out, json!({"count": 5}));
}

#[tokio::test]
async fn parallel_gives_each_branch_s_output_in_order() {
    let branch = |r: Value| json!({"StartAt": "P", "States": {"P": {"Type": "Pass", "Result": r, "End": true}}});
    let out = succeeded(
        run(
            json!({"StartAt": "Par", "States": {"Par": {"Type": "Parallel", "Branches": [
                {"StartAt": "Add", "States": {"Add": {"Type": "Task", "Resource": "fusion:step:add",
                    "Parameters": {"a.$": "$[0]", "b.$": "$[1]"}, "End": true}}},
                branch(json!("b")), branch(json!({"c": 1}))], "End": true}}}),
            json!([3, 2]),
        )
        .await,
    );
    assert_eq!(out, json!([5, "b", {"c": 1}]));
    let out = succeeded(
        run(
            json!({"StartAt": "Par", "States": {"Par": {"Type": "Parallel", "Branches": [
                {"StartAt": "Add", "States": {"Add": {"Type": "Task", "Resource": "fusion:step:add",
                    "Parameters": {"a.$": "$.x", "b.$": "$.y"}, "End": true}}},
                branch(json!("b"))], "End": true}}}),
            json!({"x": 3, "y": 2}),
        )
        .await,
    );
    assert_eq!(out, json!([5, "b"]));
}

#[tokio::test(start_paused = true)]
async fn a_failed_branch_stops_the_others_and_is_caught() {
    let host = Fake::default();
    let out = succeeded(
        run_with(
            &host,
            json!({"StartAt": "Par", "States": {
                "Par": {"Type": "Parallel", "Branches": [
                    {"StartAt": "Slow", "States": {"Slow": {"Type": "Task", "Resource": "fusion:step:slow",
                        "Parameters": {"s": 3600}, "Next": "After"}, "After": {"Type": "Pass", "End": true}}},
                    {"StartAt": "Bad", "States": {"Bad": {"Type": "Fail", "Error": "Branch.Broke", "Cause": "b2"}}}],
                    "Catch": [{"ErrorEquals": ["States.ALL"], "Next": "Handled"}], "End": true},
                "Handled": {"Type": "Pass", "End": true}}}),
            json!({}),
            Options::default(),
        )
        .await,
    );
    assert_eq!(out, json!({"Error": "Branch.Broke", "Cause": "b2"}));
}

#[tokio::test]
async fn map_runs_each_item_with_its_index() {
    let out = succeeded(
        run(
            json!({"StartAt": "M", "States": {"M": {"Type": "Map", "ItemsPath": "$.detail.shipped",
                "ItemSelector": {"parcel.$": "$$.Map.Item.Value", "index.$": "$$.Map.Item.Index",
                                 "courier.$": "$.delivery-partner"},
                "MaxConcurrency": 2,
                "ItemProcessor": {"ProcessorConfig": {"Mode": "INLINE"}, "StartAt": "Ship", "States": {
                    "Ship": {"Type": "Task", "Resource": "fusion:step:echo",
                             "ResultSelector": {"id.$": "$.parcel.id", "i.$": "$.index", "by.$": "$.courier"}, "End": true}}},
                "ResultPath": "$.shipped", "OutputPath": "$.shipped", "End": true}}}),
            json!({"delivery-partner": "UQS", "detail": {"shipped": [{"id": "a"}, {"id": "b"}, {"id": "c"}]}}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!([{"id": "a", "i": 0, "by": "UQS"}, {"id": "b", "i": 1, "by": "UQS"}, {"id": "c", "i": 2, "by": "UQS"}])
    );
    let e = failed(
        run(
            json!({"StartAt": "M", "States": {"M": {"Type": "Map", "ItemProcessor": {"StartAt": "P", "States": {
                "P": {"Type": "Pass", "End": true}}}, "End": true}}}),
            json!({"not": "a list"}),
        )
        .await,
    );
    assert_eq!(e.error, "States.Runtime");
}

#[tokio::test(start_paused = true)]
async fn timeouts_are_states_timeout() {
    let e = failed(
        run(
            json!({"StartAt": "T", "States": {"T": {"Type": "Task", "Resource": "fusion:step:slow",
                "Parameters": {"s": 100}, "TimeoutSeconds": 5, "End": true}}}),
            json!({}),
        )
        .await,
    );
    assert_eq!(e.error, "States.Timeout");
    // the timeout isn't States.TaskFailed: the catch below doesn't take it, the next one does
    let out = succeeded(
        run(
            json!({"StartAt": "T", "States": {
                "T": {"Type": "Task", "Resource": "fusion:step:slow", "Parameters": {"s": 100}, "TimeoutSecondsPath": "$.t",
                      "Catch": [{"ErrorEquals": ["States.TaskFailed"], "Next": "Wrong"},
                                {"ErrorEquals": ["States.Timeout"], "Next": "Late"}], "End": true},
                "Wrong": {"Type": "Succeed"}, "Late": {"Type": "Pass", "Result": "late", "End": true}}}),
            json!({"t": 2}),
        )
        .await,
    );
    assert_eq!(out, json!("late"));
    let e = failed(
        run(
            json!({"TimeoutSeconds": 10, "StartAt": "W", "States": {"W": {"Type": "Wait", "Seconds": 60, "End": true}}}),
            json!({}),
        )
        .await,
    );
    assert_eq!(e.error, "States.Timeout");
}

#[tokio::test(start_paused = true)]
async fn wait_then_go_on() {
    let started = tokio::time::Instant::now();
    let out = succeeded(
        run(
            json!({"StartAt": "W", "States": {"W": {"Type": "Wait", "SecondsPath": "$.s", "Next": "P"},
                "P": {"Type": "Pass", "End": true}}}),
            json!({"s": 30}),
        )
        .await,
    );
    assert_eq!(out, json!({"s": 30}));
    // a Wait ends at a time of day (kept for a restart), while this clock is paused: what really passed before the
    // sleep began, some milliseconds, is not on it
    let waited = started.elapsed();
    assert!(waited >= Duration::from_secs(29), "{waited:?}");
}

#[tokio::test]
async fn fail_takes_its_error_from_the_input() {
    let e = failed(
        run(
            json!({"StartAt": "F", "States": {"F": {"Type": "Fail", "ErrorPath": "$.code",
                "CausePath": "States.Format('order {} failed', $.id)"}}}),
            json!({"code": "Order.Failed", "id": 42}),
        )
        .await,
    );
    assert_eq!(e, AslError::new("Order.Failed", "order 42 failed"));
}

#[tokio::test]
async fn an_endless_loop_stops_at_the_transition_cap() {
    let opts = Options {
        max_transitions: 50,
        ..Options::default()
    };
    let e = failed(
        run_with(
            &Fake::default(),
            json!({"StartAt": "A", "States": {"A": {"Type": "Pass", "Next": "B"},
                "B": {"Type": "Choice", "Choices": [{"Variable": "$.never", "IsPresent": true, "Next": "End"}], "Default": "A"},
                "End": {"Type": "Succeed"}}}),
            json!({}),
            opts,
        )
        .await,
    );
    assert_eq!(e.error, "States.Runtime");
    assert!(e.cause.contains("more than 50 transitions"));
}

#[tokio::test]
async fn a_stopped_run_takes_up_where_it_was() {
    let def = json!({"StartAt": "First", "States": {
        "First": {"Type": "Task", "Resource": "fusion:step:add", "Parameters": {"a": 1, "b": 2}, "ResultPath": "$.sum", "Next": "Both"},
        "Both": {"Type": "Parallel", "Branches": [
            {"StartAt": "Quick", "States": {"Quick": {"Type": "Task", "Resource": "fusion:step:echo", "Parameters": {"q": 1}, "End": true}}},
            {"StartAt": "Hold", "States": {"Hold": {"Type": "Task", "Resource": "fusion:step:block", "Next": "Then"},
                                           "Then": {"Type": "Pass", "Result": "then", "End": true}}}],
            "ResultPath": "$.both", "Next": "Last"},
        "Last": {"Type": "Pass", "End": true}}});
    let m = parse(&def, &ok).unwrap_or_else(|e| panic!("{e:?}"));
    let stop = CancellationToken::new();
    let first = Fake {
        on_block: Some(stop.clone()),
        ..Fake::default()
    };
    let r = Execution::new(&m, &first, json!({"in": true}), None, Options::default())
        .run(stop)
        .await;
    assert_eq!(r, Err(Stop::Cancelled));
    let saved = first
        .saved
        .lock()
        .ok()
        .and_then(|s| s.clone())
        .unwrap_or_default();
    assert_eq!(saved["frames"][""]["state"], json!("Both"));
    assert_eq!(saved["frames"][""]["document"]["sum"], json!(3));
    assert_eq!(first.calls("First"), 1);
    // taken up again: First isn't run again; Hold now resolves to a different resource on this host
    let m2 = parse(
        &def.to_string()
            .replace("fusion:step:block", "fusion:step:echo")
            .parse::<Value>()
            .unwrap_or_default(),
        &ok,
    )
    .unwrap_or_else(|e| panic!("{e:?}"));
    let second = Fake::default();
    let out = succeeded(
        Execution::new(&m2, &second, json!({}), Some(saved), Options::default())
            .run(CancellationToken::new())
            .await,
    );
    assert_eq!(second.calls("First"), 0);
    assert_eq!(
        out,
        json!({"in": true, "sum": 3, "both": [{"q": 1}, "then"]})
    );
    assert!(
        *second
            .saves
            .lock()
            .map_err(|e| e.to_string())
            .unwrap_or_else(|e| panic!("{e}"))
            > 0
    );
}

#[tokio::test]
async fn a_task_is_handed_its_token_heartbeat_and_timeout() {
    let out = succeeded(
        run(
            json!({"StartAt": "T", "States": {"T": {"Type": "Task", "Resource": "fusion:step:timing.waitForTaskToken",
                "Parameters": {"token.$": "$$.Task.Token"}, "TimeoutSeconds": 300, "HeartbeatSecondsPath": "$.hb",
                "End": true}}}),
            json!({"hb": 60}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!({"timeout": 300.0, "heartbeat": 60.0, "token": true})
    );
}

#[tokio::test]
async fn jsonata_machines_as_aws_documents_them() {
    // Input and Output
    let out = succeeded(
        run(
            json!({"QueryLanguage": "JSONata", "StartAt": "IO", "States": {"IO": {"Type": "Succeed", "Output": {
                "lastName": "{% 'Last=>' & $states.input.customer.lastName %}",
                "orderValue": "{% $states.input.order.total %}"}}}}),
            json!({"customer": {"firstName": "Martha", "lastName": "Rivera"}, "order": {"items": 7, "total": 27.91}}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!({"lastName": "Last=>Rivera", "orderValue": 27.91})
    );
    // a Map over Items, each item a Pass with Output
    let out = succeeded(
        run(
            json!({"QueryLanguage": "JSONata", "StartAt": "Get", "States": {
                "Get": {"Type": "Pass", "Output": {"items": "{% $states.input.items %}"}, "Next": "Each"},
                "Each": {"Type": "Map", "Items": "{% $states.input.items %}", "End": true,
                         "ItemProcessor": {"ProcessorConfig": {"Mode": "INLINE"}, "StartAt": "T", "States": {
                             "T": {"Type": "Pass", "End": true, "Output": {"name": "{% $states.input.name %}",
                                   "total": "{% $states.input.price * $states.input.quantity %}"}}}}}}}),
            json!({"items": [{"name": "Gadget", "price": 12.5, "quantity": 2}, {"name": "Bolt", "price": 0.75, "quantity": 10}]}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!([{"name": "Gadget", "total": 25}, {"name": "Bolt", "total": 7.5}])
    );
    // a Parallel's results merged by its Output
    let out = succeeded(
        run(
            json!({"QueryLanguage": "JSONata", "StartAt": "Both", "States": {
                "Both": {"Type": "Parallel", "Output": "{% $merge($states.result) %}", "End": true, "Branches": [
                    {"StartAt": "A", "States": {"A": {"Type": "Pass", "Output": {"orderId": "{% $states.input.orderId %}"}, "End": true}}},
                    {"StartAt": "B", "States": {"B": {"Type": "Pass", "Output": {"customer": "{% $states.input.customerId %}"}, "End": true}}}]}}}),
            json!({"orderId": "12345", "customerId": "C-100"}),
        )
        .await,
    );
    assert_eq!(out, json!({"orderId": "12345", "customer": "C-100"}));
}

#[tokio::test]
async fn jsonata_tasks_choices_variables_and_errors() {
    // Arguments into a Task, its result through Output and Assign, a Condition loop over a variable
    let out = succeeded(
        run(
            json!({"QueryLanguage": "JSONata", "StartAt": "Init", "States": {
                "Init": {"Type": "Pass", "Assign": {"i": 0, "seen": []}, "Next": "Check"},
                "Check": {"Type": "Choice", "Default": "Add",
                          "Choices": [{"Condition": "{% $i >= 3 %}", "Next": "Done", "Output": {"i": "{% $i %}", "seen": "{% $seen %}"}}]},
                "Add": {"Type": "Task", "Resource": "fusion:step:add", "Arguments": {"a": "{% $i %}", "b": 1},
                        "Assign": {"i": "{% $states.result %}", "seen": "{% $append($seen, $states.result) %}"},
                        "Output": "{% $states.input %}", "TimeoutSeconds": "{% 2 + 3 %}", "Next": "Check"},
                "Done": {"Type": "Succeed"}}}),
            json!({}),
        )
        .await,
    );
    assert_eq!(out, json!({"i": 3, "seen": [1, 2, 3]}));
    // a failed Task caught: Catch's Output sees $states.errorOutput; a broken expression is
    // States.QueryEvaluationError, caught like any other error; Fail's Error and Cause from expressions
    let out = succeeded(
        run(
            json!({"QueryLanguage": "JSONata", "StartAt": "T", "States": {
                "T": {"Type": "Task", "Resource": "fusion:step:fail", "Arguments": {"error": "Order.Bad", "cause": "no stock"}, "End": true,
                      "Catch": [{"ErrorEquals": ["Order.Bad"], "Next": "Q",
                                 "Output": {"why": "{% $states.errorOutput.Cause %}", "was": "{% $states.input.n %}"}}]},
                "Q": {"Type": "Task", "Resource": "fusion:step:echo", "Arguments": "{% $states.input.nope.nope %}", "End": true,
                      "Catch": [{"ErrorEquals": ["States.QueryEvaluationError"], "Next": "Out",
                                 "Assign": {"first": "{% $states.input.why %}"}}]},
                "Out": {"Type": "Pass", "Output": {"why": "{% $first %}", "error": "{% $states.input.Error %}"}, "End": true}}}),
            json!({"n": 4}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!({"why": "no stock", "error": "States.QueryEvaluationError"})
    );
    let failed = run(
        json!({"QueryLanguage": "JSONata", "StartAt": "F", "States": {
            "F": {"Type": "Fail", "Error": "{% 'Order.' & $states.input.kind %}", "Cause": "{% $string($states.input.n) %}"}}}),
        json!({"kind": "Late", "n": 2}),
    )
    .await;
    assert_eq!(
        failed,
        Ok(Outcome::Failed(AslError::new("Order.Late", "2")))
    );
}

#[tokio::test]
async fn jsonata_state_in_a_jsonpath_machine_and_problems_named() {
    let out = succeeded(
        run(
            json!({"StartAt": "P", "States": {
                "P": {"Type": "Pass", "Parameters": {"x.$": "$.a"}, "Next": "J"},
                "J": {"Type": "Pass", "QueryLanguage": "JSONata", "Output": {"y": "{% $states.input.x * 2 %}"}, "End": true}}}),
            json!({"a": 21}),
        )
        .await,
    );
    assert_eq!(out, json!({"y": 42}));
    let e = parse(
        &json!({"QueryLanguage": "JSONata", "StartAt": "A", "States": {
            "A": {"Type": "Task", "Resource": "fusion:step:echo", "Parameters": {}, "Arguments": {"a": "{% $states.result %}"}, "Next": "B"},
            "B": {"Type": "Pass", "QueryLanguage": "JSONPath", "Output": "{% 1 + %}", "Next": "C"},
            "C": {"Type": "Choice", "Choices": [{"Variable": "$.x", "BooleanEquals": true, "Next": "D"}]},
            "D": {"Type": "Wait", "Seconds": "soon", "End": true}}}),
        &ok,
    )
    .err()
    .unwrap_or_default()
    .join("\n");
    for want in [
        "States.A.Parameters: JSONPath's",
        "States.A.Arguments.a: $states.result isn't there",
        "States.B.QueryLanguage: a state can't use JSONPath",
        "States.C.Choices[0].Condition",
        "States.D.Seconds: must be a number of seconds",
    ] {
        assert!(e.contains(want), "missing '{want}' in:\n{e}");
    }
}

fn distributed(processor_states: Value, start: &str, extra: Value) -> Value {
    let mut m = json!({"Type": "Map", "End": true,
        "ItemProcessor": {"ProcessorConfig": {"Mode": "DISTRIBUTED", "ExecutionType": "EXPRESS"},
            "StartAt": start, "States": processor_states}});
    if let (Some(o), Some(e)) = (m.as_object_mut(), extra.as_object()) {
        o.extend(e.clone());
    }
    json!({"StartAt": "M", "States": {"M": m}})
}

#[tokio::test]
async fn distributed_map_reads_csv_json_and_listings() {
    let echo = json!({"E": {"Type": "Task", "Resource": "fusion:step:echo", "End": true}});
    // CSV with its first row as headers, at most 3 items, picked with ItemSelector
    let out = succeeded(
        run(
            distributed(echo.clone(), "E", json!({
                "ItemReader": {"Resource": "arn:aws:states:::s3:getObject",
                    "Parameters": {"Bucket": "b", "Key.$": "$.key"},
                    "ReaderConfig": {"InputType": "CSV", "CSVHeaderLocation": "FIRST_ROW", "MaxItems": 3}},
                "ItemSelector": {"who.$": "$$.Map.Item.Value.name", "i.$": "$$.Map.Item.Index"}})),
            json!({"key": "rows.csv"}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!([{"who": "ann", "i": 0}, {"who": "bo", "i": 1}, {"who": "cy", "i": 2}])
    );
    // a JSON file's list found by ItemsPointer
    let out = succeeded(
        run(
            distributed(
                echo.clone(),
                "E",
                json!({
                "ItemReader": {"Resource": "arn:aws:states:::s3:getObject",
                    "Parameters": {"Bucket": "b", "Key": "doc.json"},
                    "ReaderConfig": {"InputType": "JSON", "ItemsPointer": "/data/list"}}}),
            ),
            json!({}),
        )
        .await,
    );
    assert_eq!(out, json!([{"n": 1}, {"n": 2}]));
    // every page of a listing, as AWS names the fields
    let out = succeeded(
        run(
            distributed(
                echo.clone(),
                "E",
                json!({
                "ItemReader": {"Resource": "arn:aws:states:::s3:listObjectsV2",
                    "Parameters": {"Bucket": "b"}}}),
            ),
            json!({}),
        )
        .await,
    );
    assert_eq!(out[0]["Key"], "a.jsonl");
    assert_eq!(out[1]["Key"], "b.jsonl");
    assert_eq!(out[1]["Etag"], "2");
    // every listed object read as JSON Lines and its items given in turn
    let out = succeeded(
        run(
            distributed(
                echo.clone(),
                "E",
                json!({
                "ItemReader": {"Resource": "arn:aws:states:::s3:listObjectsV2",
                    "Parameters": {"Bucket": "b"},
                    "ReaderConfig": {"InputType": "JSONL", "Transformation": "LOAD_AND_FLATTEN"}}}),
            ),
            json!({}),
        )
        .await,
    );
    assert_eq!(out, json!([{"n": 10}, {"n": 11}, {"n": 12}]));
    // a reader that fails is States.ItemReaderFailed
    let e = failed(
        run(
            distributed(
                echo,
                "E",
                json!({
                "ItemReader": {"Resource": "arn:aws:states:::s3:getObject",
                    "Parameters": {"Bucket": "b", "Key": "gone.csv"},
                    "ReaderConfig": {"InputType": "CSV"}}}),
            ),
            json!({}),
        )
        .await,
    );
    assert_eq!(e.error, "States.ItemReaderFailed");
    assert!(e.cause.contains("NoSuchKey"), "{}", e.cause);
}

#[tokio::test]
async fn distributed_map_batches_tolerates_failures_and_writes_results() {
    let echo = json!({"E": {"Type": "Task", "Resource": "fusion:step:echo", "End": true}});
    // batches of 2 with the BatchInput beside them
    let out = succeeded(
        run(
            distributed(
                echo,
                "E",
                json!({
                "ItemBatcher": {"MaxItemsPerBatch": 2, "BatchInput": {"run.$": "$.run"}},
                "ItemsPath": "$.items"}),
            ),
            json!({"run": "r1", "items": [1, 2, 3]}),
        )
        .await,
    );
    assert_eq!(
        out,
        json!([{"run": "r1", "Items": [1, 2]}, {"run": "r1", "Items": [3]}])
    );
    let odd = json!({"O": {"Type": "Task", "Resource": "fusion:step:odd_fails", "End": true}});
    let items = json!({"items": [{"n": 0}, {"n": 1}, {"n": 2}, {"n": 3}]});
    // no tolerance: one failed item fails the Map as Step Functions does
    let e = failed(
        run(
            distributed(odd.clone(), "O", json!({"ItemsPath": "$.items"})),
            items.clone(),
        )
        .await,
    );
    assert_eq!(e.error, "States.ExceedToleratedFailureThreshold");
    assert!(e.cause.contains("Odd"), "{}", e.cause);
    // half may fail: the failed ones are kept as their results
    let out = succeeded(
        run(
            distributed(
                odd.clone(),
                "O",
                json!({"ItemsPath": "$.items", "ToleratedFailurePercentage": 50}),
            ),
            items.clone(),
        )
        .await,
    );
    assert_eq!(out[0], json!({"even": 0}));
    assert_eq!(out[1]["Status"], "FAILED");
    assert_eq!(out[1]["Error"], "Odd");
    assert_eq!(out[2], json!({"even": 2}));
    // one may fail; two do
    let e = failed(
        run(
            distributed(
                odd.clone(),
                "O",
                json!({"ItemsPath": "$.items", "ToleratedFailureCount": 1}),
            ),
            items.clone(),
        )
        .await,
    );
    assert_eq!(e.error, "States.ExceedToleratedFailureThreshold");
    // WriterConfig alone: the outputs, flattened
    let lists = json!({"L": {"Type": "Pass", "Parameters": {"a.$": "$", "b": 0}, "OutputPath": "$.*", "End": true}});
    let out = succeeded(
        run(
            distributed(
                lists,
                "L",
                json!({"ResultWriter": {"WriterConfig": {"Transformation": "FLATTEN"}}}),
            ),
            json!([1, 2]),
        )
        .await,
    );
    assert_eq!(out, json!([1, 0, 2, 0]));
    // written with s3:putObject: a file per status and a manifest, and where the manifest is
    let host = Fake::default();
    let out = succeeded(
        run_with(
            &host,
            distributed(
                odd,
                "O",
                json!({"ItemsPath": "$.items", "ToleratedFailureCount": 2,
                "Label": "evens",
                "ResultWriter": {"Resource": "arn:aws:states:::s3:putObject",
                    "Parameters": {"Bucket": "out", "Prefix": "runs/"}}}),
            ),
            items,
            Options::default(),
        )
        .await,
    );
    let key = out["ResultWriterDetails"]["Key"]
        .as_str()
        .unwrap_or("")
        .to_string();
    assert_eq!(out["ResultWriterDetails"]["Bucket"], "out");
    assert!(
        key.starts_with("runs/") && key.ends_with("/manifest.json"),
        "{key}"
    );
    assert!(
        out["MapRunArn"].as_str().unwrap_or("").contains(":mapRun:"),
        "{out}"
    );
    let puts = host.puts.lock().map(|p| p.clone()).unwrap_or_default();
    assert_eq!(puts.len(), 3);
    let ok: Value =
        serde_json::from_str(puts[0]["Body"].as_str().unwrap_or("")).unwrap_or_default();
    assert_eq!(ok.as_array().map(Vec::len), Some(2));
    assert_eq!(ok[0]["Status"], "SUCCEEDED");
    assert_eq!(ok[0]["Output"], "{\"even\":0}");
    assert!(
        puts[1]["Key"]
            .as_str()
            .unwrap_or("")
            .ends_with("/FAILED_0.json")
    );
    let manifest: Value =
        serde_json::from_str(puts[2]["Body"].as_str().unwrap_or("")).unwrap_or_default();
    assert_eq!(manifest["ResultFiles"]["FAILED"][0]["Key"], puts[1]["Key"]);
}

#[tokio::test]
async fn distributed_map_in_jsonata_and_problems_named() {
    let def = json!({"QueryLanguage": "JSONata", "StartAt": "M", "States": {"M": {"Type": "Map", "End": true,
        "Items": "{% $states.input.xs %}",
        "ItemBatcher": {"MaxItemsPerBatch": "{% 1 + 1 %}", "BatchInput": {"tag": "{% $states.input.tag %}"}},
        "ToleratedFailureCount": 0,
        "ItemProcessor": {"ProcessorConfig": {"Mode": "DISTRIBUTED", "ExecutionType": "STANDARD"},
            "StartAt": "P", "States": {"P": {"Type": "Pass", "Output": "{% $count($states.input.Items) %}", "End": true}}}}}});
    let out = succeeded(run(def, json!({"xs": [1, 2, 3, 4, 5], "tag": "t"})).await);
    assert_eq!(out, json!([2, 2, 1]));
    let bad = json!({"StartAt": "M", "States": {
        "M": {"Type": "Map", "Next": "N", "ItemReader": {"Resource": "fusion:step:echo"},
            "ItemProcessor": {"StartAt": "P", "States": {"P": {"Type": "Pass", "End": true}}}},
        "N": {"Type": "Map", "End": true, "Label": "has space",
            "ItemReader": {"Parameters": {}, "ReaderConfig": {"InputType": "PARQUET", "CSVDelimiter": "DASH"}},
            "ItemBatcher": {},
            "ResultWriter": {"Resource": "arn:aws:states:::s3:putObject"},
            "ToleratedFailurePercentage": 150,
            "ItemProcessor": {"ProcessorConfig": {"Mode": "DISTRIBUTED", "ExecutionType": "SLOW"},
                "StartAt": "P", "States": {"P": {"Type": "Pass", "End": true}}}}}});
    let all = parse(&bad, &ok).err().unwrap_or_default().join("\n");
    for want in [
        "States.M.ItemReader: only a Distributed Map takes it",
        "ExecutionType: 'SLOW'",
        "ItemReader.Resource: say where",
        "PARQUET files can't be read here yet",
        "CSVDelimiter: 'DASH'",
        "set MaxItemsPerBatch or MaxInputBytesPerBatch",
        "set Resource and Parameters together",
        "ToleratedFailurePercentage: must be a number from 0 to 100",
        "Label: 'has space'",
    ] {
        assert!(all.contains(want), "missing '{want}' in:\n{all}");
    }
}
