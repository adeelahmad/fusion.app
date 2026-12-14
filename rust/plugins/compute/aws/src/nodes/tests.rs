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
    let r = answer(&job(
        "ecs_run_task",
        json!({"task_definition": "td"}),
        json!({}),
        json!({}),
    ));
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
