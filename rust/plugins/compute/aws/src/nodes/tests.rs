//! The service nodes against a stand-in AWS, on this computer.

use std::cell::RefCell;
use std::rc::Rc;

use fusion_compute_kit::net;
use serde_json::{Value, json};

use super::answer;
use super::s3::kind_of;

type Log = Rc<RefCell<Vec<Value>>>;

fn job(kind: &str, params: Value, inputs: Value, resource: Value) -> Value {
    json!({
        "kind": format!("plugin.aws.{kind}"),
        "work": "/work",
        "params": params,
        "inputs": inputs,
        "resource": resource,
        "settings": {"access_key_id": "AK", "secret_access_key": "SK", "region": "eu-west-1"},
    })
}

fn standin(answer: impl Fn(&Value) -> Value + 'static) -> Log {
    let log: Log = Rc::default();
    let l = log.clone();
    net::fake(move |req| {
        l.borrow_mut().push(req.clone());
        answer(req)
    });
    log
}

#[test]
fn s3_get_saves_the_object_as_a_new_resource() {
    let log = standin(|_| {
        json!({"status": 200, "saved": 11, "headers": {"content-length": "11", "content-type": "audio/wav",
               "etag": "\"e1\"", "last-modified": "Sun, 13 Dec 2026 10:00:00 GMT"}})
    });
    let r = answer(&job(
        "s3_get",
        json!({"bucket": "b", "key": "calls/2026/a b.wav"}),
        json!({}),
        json!({"id": 7, "kind": "other"}),
    ));
    assert_eq!(
        r["outputs"]["object"]["url"], "s3://b/calls/2026/a b.wav",
        "{r}"
    );
    assert_eq!(r["outputs"]["object"]["size"], 11);
    let res = &r["resources"][0];
    assert_eq!(res["kind"], "audio");
    assert_eq!(res["path"], "a b.wav");
    assert_eq!(res["mime"], "audio/wav");
    assert_eq!(res["facts"]["s3"]["e_tag"], "\"e1\"");
    let req = &log.borrow()[0];
    assert_eq!(req["save_to"], "/work/a b.wav");
    assert_eq!(
        req["url"],
        "https://b.s3.eu-west-1.amazonaws.com/calls/2026/a%20b.wav?x-id=GetObject"
    );
}

#[test]
fn s3_get_says_what_is_missing() {
    standin(
        |_| json!({"status": 404, "headers": {}, "body": "<Error><Code>NoSuchKey</Code><Message>no</Message></Error>"}),
    );
    let r = answer(&job("s3_get", json!({"bucket": "b"}), json!({}), json!({})));
    assert!(
        r["error"].as_str().unwrap().contains("`key` isn't set"),
        "{r}"
    );
    let r = answer(&job(
        "s3_get",
        json!({"bucket": "b", "key": "k"}),
        json!({}),
        json!({}),
    ));
    assert!(r["error"].as_str().unwrap().contains("NoSuchKey"), "{r}");
    assert!(r["retry"].is_null());
}

#[test]
fn s3_put_sends_the_items_file_under_a_filled_key() {
    let log = standin(|_| json!({"status": 200, "headers": {"etag": "\"p\""}, "body": ""}));
    // the file isn't really under /input on this computer: the size check sees none, so it is one PUT
    let r = answer(&job(
        "s3_put",
        json!({"bucket": "b", "key": "fusion/{kind}/{stem}-{id}.{ext}", "storage_class": "STANDARD_IA",
               "metadata": {"from": "fusion"}}),
        json!({}),
        json!({"id": 42, "kind": "audio", "name": "talk.wav", "path": "/input/talk.wav", "mime": "audio/wav"}),
    ));
    assert_eq!(
        r["outputs"]["object"]["key"], "fusion/audio/talk-42.wav",
        "{r}"
    );
    assert_eq!(r["outputs"]["object"]["e_tag"], "\"p\"");
    let req = &log.borrow()[0];
    assert_eq!(req["body_file"], "/input/talk.wav");
    assert_eq!(req["headers"]["content-type"], "audio/wav");
    assert_eq!(req["headers"]["x-amz-storage-class"], "STANDARD_IA");
    assert_eq!(req["headers"]["x-amz-meta-from"], "fusion");
    assert_eq!(req["headers"]["x-amz-content-sha256"], "UNSIGNED-PAYLOAD");
}

#[test]
fn s3_put_sends_wired_json_or_says_there_is_nothing() {
    let log = standin(|_| json!({"status": 200, "headers": {}, "body": ""}));
    let r = answer(&job(
        "s3_put",
        json!({"bucket": "b", "key": "out.json", "content_type": "application/json"}),
        json!({"json": {"a": 1}}),
        json!({}),
    ));
    assert!(r["error"].is_null(), "{r}");
    assert_eq!(log.borrow()[0]["body"], "{\"a\":1}");
    let r = answer(&job(
        "s3_put",
        json!({"bucket": "b", "key": "k"}),
        json!({}),
        json!({"name": "x"}),
    ));
    assert!(
        r["error"].as_str().unwrap().contains("no file to put"),
        "{r}"
    );
}

#[test]
fn s3_list_follows_pages() {
    let log = standin(|req| {
        let url = req["url"].as_str().unwrap();
        let body = if url.contains("continuation-token") {
            "<ListBucketResult><IsTruncated>false</IsTruncated><Contents><Key>p/b</Key><Size>2</Size></Contents></ListBucketResult>"
        } else {
            "<ListBucketResult><IsTruncated>true</IsTruncated><NextContinuationToken>t/1</NextContinuationToken>\
             <Contents><Key>p/a</Key><Size>1</Size></Contents></ListBucketResult>"
        };
        json!({"status": 200, "headers": {}, "body": body})
    });
    let r = answer(&job(
        "s3_list",
        json!({"bucket": "b", "prefix": "p/"}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["keys"], json!(["p/a", "p/b"]), "{r}");
    assert_eq!(r["outputs"]["objects"][1]["size"], 2);
    assert_eq!(r["outputs"]["more"], false);
    let urls: Vec<String> = log
        .borrow()
        .iter()
        .map(|r| r["url"].as_str().unwrap().to_string())
        .collect();
    assert!(
        urls[0].contains("list-type=2") && urls[0].contains("prefix=p%2F"),
        "{urls:?}"
    );
    assert!(urls[1].contains("continuation-token=t%2F1"), "{urls:?}");
}

#[test]
fn s3_delete_counts_a_missing_object_as_deleted() {
    standin(
        |_| json!({"status": 404, "headers": {}, "body": "<Error><Code>NoSuchKey</Code></Error>"}),
    );
    let r = answer(&job(
        "s3_delete",
        json!({"bucket": "b", "key": "k"}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["deleted"]["key"], "k", "{r}");
    standin(
        |_| json!({"status": 404, "headers": {}, "body": "<Error><Code>NoSuchBucket</Code></Error>"}),
    );
    let r = answer(&job(
        "s3_delete",
        json!({"bucket": "b", "key": "k"}),
        json!({}),
        json!({}),
    ));
    assert!(r["error"].as_str().unwrap().contains("NoSuchBucket"), "{r}");
}

#[test]
fn s3_presign_signs_without_calling() {
    let log = standin(|_| json!({"status": 500}));
    let r = answer(&job(
        "s3_presign",
        json!({"bucket": "b", "key": "{name}", "method": "put", "expires_in": 600}),
        json!({}),
        json!({"name": "a.wav"}),
    ));
    let url = r["outputs"]["url"].as_str().unwrap();
    assert!(
        url.starts_with("https://b.s3.eu-west-1.amazonaws.com/a.wav?"),
        "{url}"
    );
    assert!(url.contains("X-Amz-Expires=600") && url.contains("X-Amz-Signature="));
    assert!(log.borrow().is_empty());
    let r = answer(&job(
        "s3_presign",
        json!({"bucket": "b", "key": "k", "method": "POST"}),
        json!({}),
        json!({}),
    ));
    assert!(r["error"].as_str().unwrap().contains("GET or PUT"));
}

#[test]
fn lambda_invoke_gives_the_answer_and_the_log() {
    let log = standin(|_| {
        json!({"status": 200, "headers": {"x-amz-log-result": "U1RBUlQgUmVxdWVzdElkOiAx", "x-amz-executed-version": "3"},
               "body": "{\"ok\":true,\"n\":2}"})
    });
    let r = answer(&job(
        "lambda_invoke",
        json!({"function_name": "resize", "qualifier": "live", "log_type": "Tail"}),
        json!({"payload": {"key": "a.jpg"}}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["result"], json!({"ok": true, "n": 2}), "{r}");
    assert_eq!(r["outputs"]["log"], "START RequestId: 1");
    assert_eq!(r["outputs"]["status"], 200);
    assert_eq!(r["outputs"]["version"], "3");
    let req = &log.borrow()[0];
    assert_eq!(req["body"], "{\"key\":\"a.jpg\"}");
    assert_eq!(req["headers"]["x-amz-log-type"], "Tail");
    assert!(
        req["url"]
            .as_str()
            .unwrap()
            .ends_with("/functions/resize/invocations?Qualifier=live")
    );
}

#[test]
fn lambda_invoke_fails_with_the_functions_error() {
    standin(|_| {
        json!({"status": 200, "headers": {"x-amz-function-error": "Unhandled"},
               "body": "{\"errorType\":\"KeyError\",\"errorMessage\":\"'name'\"}"})
    });
    let r = answer(&job(
        "lambda_invoke",
        json!({"function_name": "f", "payload": "{}"}),
        json!({}),
        json!({}),
    ));
    let e = r["error"].as_str().unwrap();
    assert!(e.contains("the function f failed: KeyError: 'name'"), "{e}");
    assert!(r["retry"].is_null());
    standin(|_| {
        json!({"status": 200, "headers": {"x-amz-function-error": "Unhandled"},
               "body": "{\"errorMessage\":\"Task timed out after 3.00 seconds\"}"})
    });
    let r = answer(&job(
        "lambda_invoke",
        json!({"function_name": "f"}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["retry"], true, "{r}");
    standin(
        |_| json!({"status": 429, "headers": {"x-amzn-errortype": "TooManyRequestsException"}, "body": "{\"message\":\"Rate exceeded\"}"}),
    );
    let r = answer(&job(
        "lambda_invoke",
        json!({"function_name": "f"}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["retry_after_s"], 10, "{r}");
}

#[test]
fn keys_and_nodes() {
    assert_eq!(kind_of("a.MP4"), "video");
    assert_eq!(kind_of("x"), "other");
    let r = answer(&json!({"kind": "plugin.aws.s3_get", "settings": {}}));
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("access key id isn't set"),
        "{r}"
    );
}

fn sent(log: &Log, i: usize) -> Value {
    serde_json::from_str(log.borrow()[i]["body"].as_str().unwrap_or("")).unwrap_or(Value::Null)
}

#[test]
fn sqs_send_looks_the_queue_up_and_sends_the_item_by_default() {
    let log = standin(|req| {
        let target = req["headers"]["x-amz-target"].as_str().unwrap_or("");
        let body = if target.ends_with("GetQueueUrl") {
            json!({"QueueUrl": "https://sqs.eu-west-1.amazonaws.com/1/jobs"})
        } else {
            json!({"MessageId": "m1", "MD5OfMessageBody": "x"})
        };
        json!({"status": 200, "headers": {}, "body": body.to_string()})
    });
    let r = answer(&job(
        "sqs_send",
        json!({"queue_name": "jobs", "message_attributes": {"kind": "audio", "n": 2}}),
        json!({}),
        json!({"id": 9, "kind": "audio", "name": "a.wav"}),
    ));
    assert_eq!(r["outputs"]["message"]["message_id"], "m1", "{r}");
    let send = sent(&log, 1);
    assert_eq!(
        send["QueueUrl"],
        "https://sqs.eu-west-1.amazonaws.com/1/jobs"
    );
    let body: Value = serde_json::from_str(send["MessageBody"].as_str().unwrap()).unwrap();
    assert_eq!(body["resource"]["id"], 9);
    assert_eq!(send["MessageAttributes"]["kind"]["StringValue"], "audio");
    assert_eq!(send["MessageAttributes"]["n"]["DataType"], "Number");
}

#[test]
fn sqs_send_needs_a_queue() {
    standin(|_| json!({"status": 200, "headers": {}, "body": "{}"}));
    let r = answer(&job("sqs_send", json!({}), json!({}), json!({})));
    assert!(r["error"].as_str().unwrap().contains("queue_url"), "{r}");
    assert_ne!(r["retry"], true, "a setup mistake isn't tried again");
}

#[test]
fn sqs_receive_gives_bodies_and_deletes_when_asked() {
    let log = standin(|req| {
        let target = req["headers"]["x-amz-target"].as_str().unwrap_or("");
        let body = if target.ends_with("ReceiveMessage") {
            json!({"Messages": [{"MessageId": "a", "ReceiptHandle": "h1", "Body": "{\"x\":1}"},
                                {"MessageId": "b", "ReceiptHandle": "h2", "Body": "plain"}]})
        } else {
            json!({})
        };
        json!({"status": 200, "headers": {}, "body": body.to_string()})
    });
    let r = answer(&job(
        "sqs_receive",
        json!({"queue_url": "https://q", "max_number_of_messages": 50, "wait_time_seconds": 99, "delete": true}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["count"], 2, "{r}");
    assert_eq!(r["outputs"]["bodies"], json!([{"x": 1}, "plain"]));
    assert_eq!(r["outputs"]["receipt_handles"], json!(["h1", "h2"]));
    let recv = sent(&log, 0);
    assert_eq!(recv["MaxNumberOfMessages"], 10);
    assert_eq!(recv["WaitTimeSeconds"], 20);
    assert_eq!(log.borrow().len(), 3, "two deletes after the read");
    assert_eq!(sent(&log, 2)["ReceiptHandle"], "h2");
}

#[test]
fn sqs_delete_takes_the_wired_handle() {
    let log = standin(|_| json!({"status": 200, "headers": {}, "body": "{}"}));
    let r = answer(&job(
        "sqs_delete",
        json!({"queue_url": "https://q", "receipt_handle": "param"}),
        json!({"receipt_handle": "wired"}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["deleted"]["receipt_handle"], "wired", "{r}");
    assert_eq!(sent(&log, 0)["ReceiptHandle"], "wired");
}

#[test]
fn sns_publish_sends_the_wired_text() {
    let log = standin(|_| {
        json!({"status": 200, "headers": {}, "body":
            "<PublishResponse><PublishResult><MessageId>p1</MessageId></PublishResult></PublishResponse>"})
    });
    let r = answer(&job(
        "sns_publish",
        json!({"topic_arn": "arn:aws:sns:eu-west-1:1:t", "subject": "Done"}),
        json!({"body": "the run ended"}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["message"]["message_id"], "p1", "{r}");
    let body = log.borrow()[0]["body"].as_str().unwrap_or("").to_string();
    assert!(body.contains("Action=Publish"), "{body}");
    assert!(body.contains("Message=the%20run%20ended"), "{body}");
    assert!(body.contains("Subject=Done"), "{body}");
}

#[test]
fn sns_publish_needs_a_target() {
    standin(|_| json!({"status": 200, "headers": {}, "body": ""}));
    let r = answer(&job(
        "sns_publish",
        json!({"message": "x"}),
        json!({}),
        json!({}),
    ));
    assert!(r["error"].as_str().unwrap().contains("topic_arn"), "{r}");
}

#[test]
fn events_put_wraps_text_and_reports_a_refused_entry() {
    let log = standin(|_| {
        json!({"status": 200, "headers": {}, "body": json!({"FailedEntryCount": 0,
            "Entries": [{"EventId": "e1"}]}).to_string()})
    });
    let r = answer(&job(
        "events_put",
        json!({}),
        json!({"body": "hello"}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["event"]["event_id"], "e1", "{r}");
    let e = &sent(&log, 0)["Entries"][0];
    assert_eq!(e["Source"], "fusion");
    assert_eq!(e["DetailType"], "Fusion item");
    assert_eq!(e["Detail"], "{\"text\":\"hello\"}");

    standin(|_| {
        json!({"status": 200, "headers": {}, "body": json!({"FailedEntryCount": 1,
            "Entries": [{"ErrorCode": "ThrottlingException", "ErrorMessage": "slow"}]}).to_string()})
    });
    let r = answer(&job(
        "events_put",
        json!({"detail": {"a": 1}}),
        json!({}),
        json!({}),
    ));
    assert!(
        r["error"].as_str().unwrap().contains("ThrottlingException"),
        "{r}"
    );
    assert_eq!(r["retry"], true);
}

fn reply(body: Value) -> Value {
    json!({"status": 200, "headers": {}, "body": body.to_string()})
}

fn target(req: &Value) -> String {
    req["headers"]["x-amz-target"]
        .as_str()
        .unwrap_or("")
        .to_string()
}

#[test]
fn dynamodb_values_go_both_ways() {
    use super::dynamodb::{from_av, from_item, to_av};
    let plain =
        json!({"s": "a", "n": 3, "f": 1.5, "b": true, "z": null, "l": [1, "x"], "m": {"k": "v"}});
    let typed = to_av(&plain);
    assert_eq!(typed["M"]["n"], json!({"N": "3"}));
    assert_eq!(typed["M"]["l"], json!({"L": [{"N": "1"}, {"S": "x"}]}));
    assert_eq!(to_av(&json!({"S": "kept"})), json!({"S": "kept"}));
    // the layer answers tags in lower case
    let back = from_item(
        &json!({"n": {"n": "3"}, "big": {"n": "123456789012345678901234567890"},
        "m": {"m": {"k": {"s": "v"}}}, "ns": {"ns": ["1", "2"]}, "z": {"null": true}}),
    );
    assert_eq!(back["n"], 3);
    assert_eq!(back["m"], json!({"k": "v"}));
    assert_eq!(back["ns"], json!([1, 2]));
    assert_eq!(back["z"], Value::Null);
    assert!(back["big"].is_number() || back["big"].is_string());
    assert_eq!(from_av(&json!({"bool": false})), json!(false));
}

#[test]
fn dynamodb_get_and_put_take_plain_json() {
    let log = standin(|req| {
        if target(req).ends_with("GetItem") {
            reply(json!({"Item": {"pk": {"S": "a"}, "n": {"N": "7"}}}))
        } else {
            reply(json!({}))
        }
    });
    let r = answer(&job(
        "dynamodb_get",
        json!({"table_name": "t", "key": "{\"pk\": \"a\"}"}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["item"], json!({"pk": "a", "n": 7}), "{r}");
    assert_eq!(r["outputs"]["found"], true);
    assert_eq!(sent(&log, 0)["Key"], json!({"pk": {"S": "a"}}));
    let r = answer(&job(
        "dynamodb_put",
        json!({"table_name": "t", "condition_expression": "attribute_not_exists(pk)"}),
        json!({"item": {"pk": "b", "tags": ["x"]}}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["written"]["item"]["pk"], "b", "{r}");
    let put = sent(&log, 1);
    assert_eq!(put["Item"]["tags"], json!({"L": [{"S": "x"}]}));
    assert_eq!(put["ConditionExpression"], "attribute_not_exists(pk)");
}

#[test]
fn dynamodb_query_follows_pages_up_to_the_limit() {
    let log = standin(|req| {
        let body: Value =
            serde_json::from_str(req["body"].as_str().unwrap_or("")).unwrap_or_default();
        if body.get("ExclusiveStartKey").is_none() {
            reply(json!({"Items": [{"pk": {"S": "a"}, "sk": {"N": "1"}}],
                         "LastEvaluatedKey": {"pk": {"S": "a"}, "sk": {"N": "1"}}}))
        } else {
            reply(json!({"Items": [{"pk": {"S": "a"}, "sk": {"N": "2"}}]}))
        }
    });
    let r = answer(&job(
        "dynamodb_query",
        json!({"table_name": "t", "key_condition_expression": "pk = :p",
               "expression_attribute_values": {":p": "a"}}),
        json!({}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["count"], 2, "{r}");
    assert_eq!(r["outputs"]["more"], false);
    assert_eq!(
        sent(&log, 0)["ExpressionAttributeValues"],
        json!({":p": {"S": "a"}})
    );
    assert_eq!(
        sent(&log, 1)["ExclusiveStartKey"],
        json!({"pk": {"S": "a"}, "sk": {"N": "1"}})
    );
}

#[test]
fn sfn_start_waits_and_gives_the_output() {
    let log = standin(|req| {
        if target(req).ends_with("StartExecution") {
            reply(json!({"executionArn": "arn:x:1", "startDate": 1.0}))
        } else {
            reply(json!({"executionArn": "arn:x:1", "status": "SUCCEEDED", "output": "{\"ok\":1}"}))
        }
    });
    let mut j = job(
        "sfn_start",
        json!({"state_machine_arn": "arn:sm", "wait": true, "name": "run-{id}"}),
        json!({}),
        json!({"id": 4}),
    );
    let r = answer(&j);
    assert_eq!(r["pending"], true, "{r}");
    let start = sent(&log, 0);
    assert_eq!(start["name"], "run-4");
    assert!(start["input"].as_str().unwrap().contains("\"resource\""));
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert_eq!(r["outputs"]["output"], json!({"ok": 1}), "{r}");
}

#[test]
fn sfn_describe_fails_with_the_executions_error() {
    standin(|_| {
        reply(
            json!({"executionArn": "arn:x:2", "status": "FAILED", "error": "States.TaskFailed", "cause": "boom"}),
        )
    });
    let r = answer(&job(
        "sfn_describe",
        json!({}),
        json!({"execution_arn": "arn:x:2"}),
        json!({}),
    ));
    let e = r["error"].as_str().unwrap();
    assert!(
        e.contains("FAILED") && e.contains("States.TaskFailed") && e.contains("boom"),
        "{r}"
    );
}

#[test]
fn batch_submit_names_the_job_and_waits_for_it() {
    let log = standin(|req| {
        let url = req["url"].as_str().unwrap_or("");
        if url.ends_with("/v1/submitjob") {
            reply(json!({"jobId": "j1", "jobName": "n", "jobArn": "arn:j1"}))
        } else {
            reply(
                json!({"jobs": [{"jobId": "j1", "status": "FAILED", "statusReason": "Essential container exited",
                                   "container": {"logStreamName": "s/1"}}]}),
            )
        }
    });
    let mut j = job(
        "batch_submit",
        json!({"job_queue": "q", "job_definition": "d", "job_name": "{stem} v2", "wait": true,
               "parameters": {"in": "s3://b/k"}}),
        json!({}),
        json!({"id": 3, "name": "a b.wav"}),
    );
    j["checkpoint"] = json!({"quoted": true});
    let r = answer(&j);
    assert_eq!(r["checkpoint"]["job_id"], "j1", "{r}");
    let s = sent(&log, 0);
    assert_eq!(s["jobName"], "a-b-v2");
    assert_eq!(s["parameters"]["in"], "s3://b/k");
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("Essential container exited"),
        "{r}"
    );
}

#[test]
fn ecs_run_task_defaults_to_fargate_and_reads_exit_codes() {
    let log = standin(|req| {
        if target(req).ends_with("RunTask") {
            reply(json!({"tasks": [{"taskArn": "arn:t1"}], "failures": []}))
        } else {
            reply(
                json!({"tasks": [{"taskArn": "arn:t1", "lastStatus": "STOPPED", "stoppedReason": "done",
                "containers": [{"name": "app", "exitCode": 0}]}]}),
            )
        }
    });
    let mut j = job(
        "ecs_run_task",
        json!({"task_definition": "td:1", "cluster": "c", "wait": true,
               "network_configuration": {"awsvpcConfiguration": {"subnets": ["s-1"]}}}),
        json!({}),
        json!({}),
    );
    j["checkpoint"] = json!({"quoted": true, "usd_per_hour": 0.05});
    let r = answer(&j);
    assert_eq!(r["pending"], true, "{r}");
    let s = sent(&log, 0);
    assert_eq!(s["launchType"], "FARGATE");
    assert_eq!(
        s["networkConfiguration"]["awsvpcConfiguration"]["subnets"][0],
        "s-1"
    );
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert_eq!(r["outputs"]["exit_codes"][0]["exit_code"], 0, "{r}");
}

#[test]
fn ecs_run_task_with_no_room_is_tried_again() {
    standin(|_| reply(json!({"tasks": [], "failures": [{"reason": "RESOURCE:MEMORY"}]})));
    let mut j = job(
        "ecs_run_task",
        json!({"task_definition": "td"}),
        json!({}),
        json!({}),
    );
    j["checkpoint"] = json!({"quoted": true, "usd_per_hour": 0.05});
    let r = answer(&j);
    assert!(
        r["error"].as_str().unwrap().contains("RESOURCE:MEMORY"),
        "{r}"
    );
    assert_eq!(r["retry"], true);
}

#[test]
fn sagemaker_process_builds_the_job_and_waits() {
    let log = standin(|req| {
        if target(req).ends_with("CreateProcessingJob") {
            reply(json!({"ProcessingJobArn": "arn:p"}))
        } else {
            reply(
                json!({"ProcessingJobStatus": "Completed", "ProcessingJobArn": "arn:p",
                "ProcessingOutputConfig": {"Outputs": [{"OutputName": "out",
                    "S3Output": {"S3Uri": "s3://b/out", "LocalPath": "/opt/ml/processing/output/out"}}]}}),
            )
        }
    });
    let mut j = job(
        "sagemaker_process",
        json!({"image_uri": "1.dkr.ecr/x:1", "role_arn": "arn:role", "wait": true,
               "processing_job_name": "clean {stem}",
               "container_arguments": ["--fast"],
               "inputs": [{"name": "in", "s3_uri": "s3://b/in"}],
               "outputs": [{"name": "out", "s3_uri": "s3://b/out"}]}),
        json!({}),
        json!({"id": 2, "name": "a.csv"}),
    );
    j["checkpoint"] = json!({"quoted": true});
    let r = answer(&j);
    assert_eq!(r["pending"], true, "{r}");
    let c = sent(&log, 0);
    assert!(
        c["ProcessingJobName"]
            .as_str()
            .unwrap()
            .starts_with("clean-a-"),
        "{c}"
    );
    assert_eq!(
        c["AppSpecification"]["ContainerArguments"],
        json!(["--fast"])
    );
    assert_eq!(
        c["ProcessingResources"]["ClusterConfig"]["InstanceType"],
        "ml.m5.xlarge"
    );
    assert_eq!(
        c["ProcessingInputs"][0]["S3Input"]["LocalPath"],
        "/opt/ml/processing/input/in"
    );
    assert_eq!(
        c["ProcessingOutputConfig"]["Outputs"][0]["S3Output"]["S3Uri"],
        "s3://b/out"
    );
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert_eq!(r["outputs"]["outputs"][0]["s3_uri"], "s3://b/out", "{r}");
}

#[test]
fn sagemaker_process_needs_a_role() {
    standin(|_| reply(json!({})));
    let r = answer(&job(
        "sagemaker_process",
        json!({"image_uri": "x"}),
        json!({}),
        json!({}),
    ));
    assert!(
        r["error"].as_str().unwrap().contains("execution role"),
        "{r}"
    );
}

#[test]
fn sagemaker_transform_fails_with_the_reason() {
    let log = standin(|req| {
        if target(req).ends_with("CreateTransformJob") {
            reply(json!({"TransformJobArn": "arn:t"}))
        } else {
            reply(
                json!({"TransformJobStatus": "Failed", "FailureReason": "ClientError: bad input"}),
            )
        }
    });
    let mut j = job(
        "sagemaker_transform",
        json!({"model_name": "m", "s3_output_path": "s3://b/o", "wait": true, "content_type": "text/csv",
               "split_type": "Line", "role_arn": "unused"}),
        json!({"s3_uri": "s3://b/i"}),
        json!({"id": 1}),
    );
    j["checkpoint"] = json!({"quoted": true});
    let r = answer(&j);
    let c = sent(&log, 0);
    assert_eq!(
        c["TransformInput"]["DataSource"]["S3DataSource"]["S3Uri"], "s3://b/i",
        "{c}"
    );
    assert_eq!(c["TransformInput"]["ContentType"], "text/csv");
    assert_eq!(c["TransformResources"]["InstanceType"], "ml.m5.large");
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert!(r["error"].as_str().unwrap().contains("bad input"), "{r}");
}

#[test]
fn s3_times_and_events_are_read() {
    use super::s3::{event_objects, modified_s};
    assert_eq!(modified_s("1970-01-02T00:00:01.000Z"), Some(86_401));
    assert_eq!(modified_s("2026-12-14T04:00:00.000Z"), Some(1_797_220_800));
    assert_eq!(modified_s("nope"), None);
    let record = json!({"Records": [{"s3": {"bucket": {"name": "b"},
        "object": {"key": "in/a+b%C3%A9.wav", "versionId": "v1"}}}]});
    assert_eq!(
        event_objects(&record),
        [(
            "b".to_string(),
            "in/a bé.wav".to_string(),
            Some("v1".to_string())
        )]
    );
    // an SQS body holding an SNS message holding the event
    let sns = json!({"Type": "Notification", "Message": record.to_string()}).to_string();
    assert_eq!(event_objects(&json!([sns])).len(), 1);
    let eb = json!({"detail-type": "Object Created",
        "detail": {"bucket": {"name": "b"}, "object": {"key": "x y.png"}}});
    assert_eq!(event_objects(&eb)[0].1, "x y.png");
    assert!(event_objects(&json!("not json")).is_empty());
}

#[test]
fn s3_get_brings_in_every_object_an_event_names() {
    let log = standin(|req| {
        if req["url"].as_str().unwrap_or("").contains("gone") {
            json!({"status": 404, "headers": {}, "body": "<Error><Code>NoSuchKey</Code></Error>"})
        } else {
            json!({"status": 200, "saved": 3, "headers": {"content-length": "3"}})
        }
    });
    let event = json!({"Records": [
        {"s3": {"bucket": {"name": "b"}, "object": {"key": "a/x.wav"}}},
        {"s3": {"bucket": {"name": "b"}, "object": {"key": "b/x.wav"}}},
        {"s3": {"bucket": {"name": "b"}, "object": {"key": "gone.wav"}}}]});
    let r = answer(&job(
        "s3_get",
        json!({}),
        json!({"event": event}),
        json!({"id": 0, "kind": "none"}),
    ));
    assert_eq!(r["outputs"]["count"], 2, "{r}");
    let res = r["resources"].as_array().unwrap();
    assert_eq!(res[0]["part"], "s3://b/a/x.wav");
    assert_eq!(res[0]["path"], "x.wav");
    assert_eq!(res[1]["path"], "x-2.wav", "same last part, another file");
    assert_eq!(log.borrow()[1]["save_to"], "/work/x-2.wav");
}

#[test]
fn s3_import_skips_old_objects_and_folders() {
    let now = fusion_compute_kit::job::now() as u64;
    let fresh = {
        // an ISO time for now, built back from seconds
        let days = now / 86_400;
        let (y, m, d) = civil(days as i64);
        format!("{y:04}-{m:02}-{d:02}T00:00:00.000Z")
    };
    let list = format!(
        "<ListBucketResult><IsTruncated>false</IsTruncated>\
         <Contents><Key>in/</Key><LastModified>{fresh}</LastModified></Contents>\
         <Contents><Key>in/new.mp4</Key><LastModified>{fresh}</LastModified></Contents>\
         <Contents><Key>in/old.mp4</Key><LastModified>2001-01-01T00:00:00.000Z</LastModified></Contents>\
         </ListBucketResult>"
    );
    let log = standin(move |req| {
        if req["url"].as_str().unwrap_or("").contains("list-type=2") {
            json!({"status": 200, "headers": {}, "body": list})
        } else {
            json!({"status": 200, "saved": 1, "headers": {}})
        }
    });
    let r = answer(&job(
        "s3_import",
        json!({"bucket": "b", "prefix": "in/", "newer_than_s": 3 * 86_400}),
        json!({}),
        json!({"id": 0, "kind": "none"}),
    ));
    assert_eq!(r["outputs"]["count"], 1, "{r}");
    assert_eq!(r["resources"][0]["part"], "s3://b/in/new.mp4");
    assert_eq!(r["resources"][0]["kind"], "video");
    assert_eq!(log.borrow().len(), 2, "one list, one download");
}

/// (year, month, day) from days since 1970.
fn civil(z: i64) -> (i64, i64, i64) {
    let z = z + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z - era * 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    (yoe + era * 400 + i64::from(m <= 2), m, d)
}

#[test]
fn sqs_delete_takes_a_list_of_handles() {
    let log = standin(|_| json!({"status": 200, "headers": {}, "body": "{}"}));
    let r = answer(&job(
        "sqs_delete",
        json!({"queue_url": "https://q"}),
        json!({"receipt_handles": ["h1", "h2"]}),
        json!({"id": 0, "kind": "none"}),
    ));
    assert_eq!(r["outputs"]["deleted"]["count"], 2, "{r}");
    assert_eq!(sent(&log, 1)["ReceiptHandle"], "h2");
}

fn machine(params: Value, extra: Value) -> Value {
    let mut j = job("machine", params, json!({}), json!({}));
    j["settings"]["machine_image"] = json!("ami-1");
    j["settings"]["machine_security_group"] = json!("sg-1");
    j["settings"]["machine_subnet"] = json!("subnet-1");
    j["settings"]["machine_usd_per_hour"] = json!(0.21);
    if let (Some(s), Some(e)) = (j["settings"].as_object_mut(), extra.as_object()) {
        s.extend(e.clone());
    }
    j
}

fn ec2_ok(xml: &str) -> Value {
    json!({"status": 200, "headers": {"content-type": "text/xml"}, "body": xml})
}

fn form(log: &Log, i: usize) -> String {
    log.borrow()[i]["body"].as_str().unwrap_or("").to_string()
}

#[test]
fn machine_quote_is_the_owners_price_and_says_where_to_set_it() {
    let r = answer(&machine(
        json!({"action": "quote", "spot": true}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["usd_per_hour"], 0.21, "{r}");
    assert!(
        r["outputs"]["what"]
            .as_str()
            .unwrap()
            .contains("m8i.xlarge (spot) in eu-west-1")
    );
    let r = answer(&machine(
        json!({"action": "quote"}),
        json!({"machine_usd_per_hour": 0}),
    ));
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("Settings › Plugins › AWS"),
        "{r}"
    );
}

#[test]
fn machine_launch_starts_one_tagged_instance_that_ends_itself() {
    let log = standin(|_| {
        ec2_ok(
            "<RunInstancesResponse><instancesSet><item><instanceId>i-0abc</instanceId></item></instancesSet></RunInstancesResponse>",
        )
    });
    let r = answer(&machine(
        json!({"action": "launch", "pool": "cpu", "name": "fusion-cpu-1", "user_data": "#!/bin/sh\necho hi\n",
               "machine_type": "c8i.large", "spot": true}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["id"], "i-0abc", "{r}");
    let f = form(&log, 0);
    for want in [
        "Action=RunInstances",
        "ImageId=ami-1",
        "InstanceType=c8i.large",
        "MinCount=1",
        "MaxCount=1",
        "InstanceInitiatedShutdownBehavior=terminate",
        "CpuOptions.NestedVirtualization=enabled",
        "SecurityGroupId.1=sg-1",
        "SubnetId=subnet-1",
        "TagSpecification.1.ResourceType=instance",
        "TagSpecification.1.Tag.1.Key=fusion%3Apool",
        "TagSpecification.1.Tag.1.Value=cpu",
        "InstanceMarketOptions.MarketType=spot",
        "InstanceMarketOptions.SpotOptions.InstanceInterruptionBehavior=terminate",
        "InstanceMarketOptions.SpotOptions.MaxPrice=0.2100",
        // base64 of the user data
        "UserData=IyEvYmluL3NoCmVjaG8gaGkK",
    ] {
        assert!(f.contains(want), "{want} in {f}");
    }
}

#[test]
fn machine_list_reads_the_pools_instances_and_spots_taken_back() {
    let log = standin(|_| {
        ec2_ok(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet>\
             <item><instanceId>i-1</instanceId><instanceState><name>running</name></instanceState>\
             <ipAddress>198.51.100.7</ipAddress><tagSet><item><key>Name</key><value>fusion-cpu-1</value></item></tagSet></item>\
             <item><instanceId>i-2</instanceId><instanceState><name>terminated</name></instanceState>\
             <stateReason><code>Server.SpotInstanceTermination</code><message>x</message></stateReason></item>\
             <item><instanceId>i-3</instanceId><instanceState><name>shutting-down</name></instanceState></item>\
             </instancesSet></item></reservationSet></DescribeInstancesResponse>",
        )
    });
    let r = answer(&machine(
        json!({"action": "list", "pool": "cpu"}),
        json!({}),
    ));
    let m = r["outputs"]["machines"].as_array().unwrap();
    assert_eq!(m.len(), 3, "{r}");
    assert_eq!(m[0]["id"], "i-1");
    assert_eq!(m[0]["name"], "fusion-cpu-1");
    assert_eq!(m[0]["state"], "running");
    assert_eq!(m[0]["address"], "198.51.100.7");
    assert_eq!(m[1]["state"], "interrupted");
    assert_eq!(m[2]["state"], "stopping");
    let f = form(&log, 0);
    assert!(f.contains("Filter.1.Name=tag%3Afusion%3Apool"), "{f}");
    assert!(f.contains("Filter.1.Value.1=cpu"), "{f}");
}

#[test]
fn machine_terminate_of_one_already_gone_is_fine() {
    standin(
        |_| json!({"status": 400, "headers": {}, "body": "<Response><Errors><Error><Code>InvalidInstanceID.NotFound</Code><Message>gone</Message></Error></Errors></Response>"}),
    );
    let r = answer(&machine(
        json!({"action": "terminate", "id": "i-9"}),
        json!({}),
    ));
    assert_eq!(r["outputs"]["ok"], true, "{r}");
}

#[test]
fn base64_matches_the_standard() {
    use super::machine::base64;
    assert_eq!(base64(b""), "");
    assert_eq!(base64(b"f"), "Zg==");
    assert_eq!(base64(b"fo"), "Zm8=");
    assert_eq!(base64(b"foo"), "Zm9v");
    assert_eq!(base64(b"foobar"), "Zm9vYmFy");
}

#[test]
fn sagemaker_process_quotes_starts_meters_and_stops_when_told() {
    let log = standin(|req| {
        if target(req).ends_with("CreateProcessingJob") {
            reply(json!({"ProcessingJobArn": "arn:p"}))
        } else if target(req).ends_with("StopProcessingJob") {
            reply(json!({}))
        } else {
            reply(json!({"ProcessingJobStatus": "InProgress"}))
        }
    });
    let mut j = job(
        "sagemaker_process",
        json!({"image_uri": "x", "role_arn": "arn:role", "wait": true, "instance_count": 2,
               "max_runtime_in_seconds": 7200}),
        json!({}),
        json!({"id": 2}),
    );
    // 1. the quote: nothing started, nothing called
    let r = answer(&j);
    assert!(log.borrow().is_empty(), "{:?}", log.borrow());
    assert_eq!(r["pending"], true, "{r}");
    let m = &r["meter"];
    assert_eq!(m["service"], "aws:sagemaker:ml.m5.xlarge", "{r}");
    assert_eq!(m["running"], false);
    assert!(
        (m["usd_per_hour"].as_f64().unwrap() - 0.46).abs() < 1e-9,
        "{m}"
    );
    assert_eq!(m["hours"], 2.0);
    let name = r["checkpoint"]["name"].as_str().unwrap().to_string();
    // 2. called again: the quoted job starts, under the quoted name, and is metered
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert_eq!(sent(&log, 0)["ProcessingJobName"], name.as_str());
    assert_eq!(r["meter"]["running"], true, "{r}");
    assert_eq!(r["meter"]["key"], "processing");
    // 3. a poll while it runs: still metered
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert_eq!(r["meter"]["running"], true, "{r}");
    // 4. the cost layer says stop: the job is stopped and the node fails, saying why
    let mut c = r["checkpoint"].clone();
    c["fusion_stop"] = json!("the OK's cap of $5 is reached");
    j["checkpoint"] = c;
    let r = answer(&j);
    assert!(target(log.borrow().last().unwrap()).ends_with("StopProcessingJob"));
    assert_eq!(sent(&log, 2)["ProcessingJobName"], name.as_str());
    let e = r["error"].as_str().unwrap();
    assert!(e.contains("cap of $5"), "{r}");
    assert_ne!(r["retry"], true);
}

#[test]
fn ecs_run_task_prices_fargate_from_the_task_definition_and_books_an_unwaited_task() {
    let log = standin(|req| {
        if target(req).ends_with("DescribeTaskDefinition") {
            reply(json!({"taskDefinition": {"cpu": "1024", "memory": "2048"}}))
        } else {
            reply(json!({"tasks": [{"taskArn": "arn:t1"}], "failures": []}))
        }
    });
    let mut j = job(
        "ecs_run_task",
        json!({"task_definition": "td:1", "cluster": "c", "count": 2, "hours": 3}),
        json!({}),
        json!({}),
    );
    let r = answer(&j);
    let m = &r["meter"];
    assert_eq!(m["service"], "aws:ecs:c", "{r}");
    let rate = (0.040_48 + 2.0 * 0.004_445) * 2.0;
    assert!(
        (m["usd_per_hour"].as_f64().unwrap() - rate).abs() < 1e-9,
        "{m}"
    );
    assert_eq!(m["hours"], 3.0);
    // the price found is kept: starting doesn't look the definition up again
    j["checkpoint"] = r["checkpoint"].clone();
    let r = answer(&j);
    assert_eq!(log.borrow().len(), 2);
    assert_eq!(r["outputs"]["task_arns"][0], "arn:t1", "{r}");
    // not waited for: booked at its quote
    assert!(
        (r["cost"].as_f64().unwrap() - rate * 3.0).abs() < 1e-5,
        "{r}"
    );
}

#[test]
fn batch_submit_terminates_the_job_when_told() {
    let log = standin(|_| reply(json!({})));
    let mut j = job(
        "batch_submit",
        json!({"job_queue": "q", "job_definition": "d", "wait": true, "usd_per_hour": 0.5,
               "timeout": {"attempt_duration_seconds": 1800}}),
        json!({}),
        json!({"id": 1}),
    );
    let r = answer(&j);
    assert_eq!(r["meter"]["service"], "aws:batch:q", "{r}");
    assert_eq!(r["meter"]["usd_per_hour"], 0.5);
    assert_eq!(r["meter"]["hours"], 0.5);
    j["checkpoint"] = json!({"job_id": "j1", "fusion_stop": "the AWS budget is spent"});
    let r = answer(&j);
    let s = sent(&log, 0);
    assert_eq!(s["jobId"], "j1", "{s}");
    assert!(s["reason"].as_str().unwrap().contains("budget"));
    assert!(
        r["error"]
            .as_str()
            .unwrap()
            .contains("the AWS budget is spent"),
        "{r}"
    );
}
