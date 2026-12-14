//! The AWS layer against an AWS emulator on this computer (moto or LocalStack): every protocol, real answers,
//! real errors. Never against AWS itself. Runs only when `FUSION_AWS_EMULATOR` names the emulator
//! (`http://127.0.0.1:5000`); `rust/tools/aws_emulator_e2e.sh` starts moto and sets it.

use fusion_compute_kit::aws::{Aws, Class, call, sts};
use fusion_compute_kit::net;
use serde_json::{Value, json};

/// The host's `fusion.http`, done for real (no files: tests send bodies inline).
fn real(req: &Value) -> Value {
    let agent: ureq::Agent = ureq::Agent::config_builder()
        .http_status_as_error(false)
        .build()
        .into();
    let url = req["url"].as_str().unwrap_or("");
    let method = req["method"].as_str().unwrap_or("GET");
    let mut b = ureq::http::Request::builder().method(method).uri(url);
    for (k, v) in req["headers"].as_object().into_iter().flatten() {
        b = b.header(k.as_str(), v.as_str().unwrap_or(""));
    }
    let body = req["body"].as_str().unwrap_or("").as_bytes().to_vec();
    let sent = match b.body(body) {
        Ok(r) => agent.run(r),
        Err(e) => return json!({"status": 0, "error": e.to_string()}),
    };
    match sent {
        Ok(mut r) => {
            let headers: serde_json::Map<String, Value> = r
                .headers()
                .iter()
                .filter_map(|(k, v)| Some((k.to_string(), json!(v.to_str().ok()?))))
                .collect();
            let status = r.status().as_u16();
            let text = r.body_mut().read_to_string().unwrap_or_default();
            json!({"status": status, "headers": headers, "body": text})
        }
        Err(e) => json!({"status": 0, "error": e.to_string()}),
    }
}

fn emulator() -> Option<Aws> {
    let url = std::env::var("FUSION_AWS_EMULATOR").ok()?;
    net::fake(real);
    Aws::from_settings(
        &json!({"access_key_id": "testing", "secret_access_key": "testing",
        "region": "us-east-1", "endpoint": url}),
    )
    .ok()
}

macro_rules! need_emulator {
    () => {
        match emulator() {
            Some(a) => a,
            None => {
                eprintln!("FUSION_AWS_EMULATOR isn't set: run rust/tools/aws_emulator_e2e.sh");
                return;
            }
        }
    };
}

#[test]
fn sts_whoami_and_a_role() {
    let aws = need_emulator!();
    let (arn, account) = sts::whoami(&aws).unwrap();
    assert!(arn.starts_with("arn:aws:"), "{arn}");
    assert_eq!(account.len(), 12);
    let keys = sts::assume_role(
        &aws,
        &format!("arn:aws:iam::{account}:role/fusion"),
        "e2e",
        "x",
        900,
    )
    .unwrap();
    assert!(!keys.token.is_empty());
    let id = aws
        .call("sts", "GetCallerIdentity", &json!({}), json!({}))
        .unwrap();
    assert_eq!(id["account"], json!(account));
}

#[test]
fn s3_put_list_head_get_delete() {
    let aws = need_emulator!();
    aws.s3(
        "S3 CreateBucket",
        "PUT",
        "fusion-e2e",
        "",
        "",
        vec![],
        None,
        json!({}),
    )
    .unwrap();
    let put = aws
        .call(
            "s3",
            "PutObject",
            &json!({"bucket": "fusion-e2e", "key": "in/a b.txt",
            "body": "hello", "content_type": "text/plain", "metadata": {"from": "fusion"}}),
            json!({}),
        )
        .unwrap();
    assert!(put["e_tag"].as_str().unwrap().contains('"'), "{put}");
    let list = aws
        .call(
            "s3",
            "ListObjectsV2",
            &json!({"bucket": "fusion-e2e", "prefix": "in/"}),
            json!({}),
        )
        .unwrap();
    assert_eq!(list["key_count"], 1, "{list}");
    assert_eq!(list["contents"][0]["key"], "in/a b.txt");
    assert_eq!(list["contents"][0]["size"], 5);
    let head = aws
        .call(
            "s3",
            "HeadObject",
            &json!({"Bucket": "fusion-e2e", "Key": "in/a b.txt"}),
            json!({}),
        )
        .unwrap();
    assert_eq!(head["content_length"], 5, "{head}");
    assert_eq!(head["metadata"]["from"], "fusion");
    let got = aws
        .call(
            "s3",
            "GetObject",
            &json!({"bucket": "fusion-e2e", "key": "in/a b.txt"}),
            json!({}),
        )
        .unwrap();
    assert_eq!(got["body"], "hello");
    aws.call(
        "s3",
        "DeleteObject",
        &json!({"bucket": "fusion-e2e", "key": "in/a b.txt"}),
        json!({}),
    )
    .unwrap();
    let gone = aws
        .call(
            "s3",
            "GetObject",
            &json!({"bucket": "fusion-e2e", "key": "in/a b.txt"}),
            json!({}),
        )
        .unwrap_err();
    assert!(gone.not_found(), "{gone}");
    let nobucket = aws
        .call(
            "s3",
            "ListObjectsV2",
            &json!({"bucket": "no-such-bucket-here"}),
            json!({}),
        )
        .unwrap_err();
    assert_eq!(nobucket.code, "NoSuchBucket");
    assert_eq!(nobucket.class, Class::Permanent);
}

#[test]
fn sqs_send_receive_delete() {
    let aws = need_emulator!();
    aws.json(
        "sqs",
        "AmazonSQS.CreateQueue",
        "1.0",
        &json!({"QueueName": "fusion-e2e"}),
    )
    .unwrap();
    let url = aws
        .call(
            "sqs",
            "GetQueueUrl",
            &json!({"queue_name": "fusion-e2e"}),
            json!({}),
        )
        .unwrap()["queue_url"]
        .as_str()
        .unwrap()
        .to_string();
    let sent = aws
        .call(
            "sqs",
            "SendMessage",
            &json!({"queue_url": url, "message_body": "{\"x\":1}",
            "message_attributes": {"kind": {"DataType": "String", "StringValue": "audio"}}}),
            json!({}),
        )
        .unwrap();
    assert!(sent["message_id"].is_string(), "{sent}");
    let got = aws
        .call(
            "sqs",
            "ReceiveMessage",
            &json!({"queue_url": url, "max_number_of_messages": 5,
            "message_attribute_names": ["All"]}),
            json!({}),
        )
        .unwrap();
    let m = &got["messages"][0];
    assert_eq!(m["body"], "{\"x\":1}", "{got}");
    assert_eq!(m["message_attributes"]["kind"]["string_value"], "audio");
    aws.call(
        "sqs",
        "DeleteMessage",
        &json!({"queue_url": url, "receipt_handle": m["receipt_handle"]}),
        json!({}),
    )
    .unwrap();
    let missing = aws
        .call(
            "sqs",
            "GetQueueUrl",
            &json!({"queue_name": "nope"}),
            json!({}),
        )
        .unwrap_err();
    assert!(missing.not_found(), "{missing}");
}

#[test]
fn sns_and_eventbridge_publish() {
    let aws = need_emulator!();
    let t = aws
        .query(
            "sns",
            "2010-03-31",
            "CreateTopic",
            &[("Name".into(), "fusion-e2e".into())],
        )
        .unwrap();
    let arn = t.find_text("TopicArn").unwrap().to_string();
    let p = aws
        .call(
            "sns",
            "Publish",
            &json!({"topic_arn": arn, "message": "done", "subject": "Fusion",
            "message_attributes": {"kind": {"DataType": "String", "StringValue": "audio"}}}),
            json!({}),
        )
        .unwrap();
    assert!(p["message_id"].is_string(), "{p}");
    let e = aws
        .call(
            "eventbridge",
            "PutEvents",
            &json!({"entries": [{"source": "fusion", "detail_type": "run.done",
            "detail": "{\"ok\":true}"}]}),
            json!({}),
        )
        .unwrap();
    assert_eq!(e["failed_entry_count"], 0, "{e}");
}

#[test]
fn step_functions_start_and_describe() {
    let aws = need_emulator!();
    let def = json!({"StartAt": "P", "States": {"P": {"Type": "Pass", "End": true}}}).to_string();
    let sm = aws
        .json(
            "states",
            "AWSStepFunctions.CreateStateMachine",
            "1.0",
            &json!({"name": "fusion-e2e",
            "definition": def, "roleArn": "arn:aws:iam::123456789012:role/sfn"}),
        )
        .unwrap();
    let start = aws
        .call(
            "sfn",
            "StartExecution",
            &json!({"state_machine_arn": sm["stateMachineArn"], "input": "{\"a\":1}"}),
            json!({}),
        )
        .unwrap();
    let d = aws
        .call(
            "sfn",
            "DescribeExecution",
            &json!({"execution_arn": start["execution_arn"]}),
            json!({}),
        )
        .unwrap();
    assert!(d["status"].is_string(), "{d}");
}

#[test]
fn dynamodb_put_get_query() {
    let aws = need_emulator!();
    aws.json("dynamodb", "DynamoDB_20120810.CreateTable", "1.0", &json!({"TableName": "fusion-e2e",
        "KeySchema": [{"AttributeName": "pk", "KeyType": "HASH"}, {"AttributeName": "sk", "KeyType": "RANGE"}],
        "AttributeDefinitions": [{"AttributeName": "pk", "AttributeType": "S"}, {"AttributeName": "sk", "AttributeType": "S"}],
        "BillingMode": "PAY_PER_REQUEST"}))
        .unwrap();
    aws.call(
        "dynamodb",
        "PutItem",
        &json!({"table_name": "fusion-e2e",
        "item": {"pk": {"S": "p1"}, "sk": {"S": "a"}, "n": {"N": "3"}}}),
        json!({}),
    )
    .unwrap();
    let got = aws
        .call(
            "dynamodb",
            "GetItem",
            &json!({"table_name": "fusion-e2e", "key": {"pk": {"S": "p1"}, "sk": {"S": "a"}}}),
            json!({}),
        )
        .unwrap();
    assert_eq!(got["item"]["n"]["n"], "3", "{got}");
    let q = aws
        .call(
            "dynamodb",
            "Query",
            &json!({"table_name": "fusion-e2e", "key_condition_expression": "pk = :p",
            "expression_attribute_values": {":p": {"S": "p1"}}}),
            json!({}),
        )
        .unwrap();
    assert_eq!(q["count"], 1, "{q}");
}

#[test]
fn ec2_run_describe_terminate() {
    let aws = need_emulator!();
    let run = aws
        .call("ec2", "RunInstances", &json!({"image_id": "ami-12c6146b", "instance_type": "t3.micro",
            "min_count": 1, "max_count": 1,
            "tag_specifications": [{"resource_type": "instance", "tags": [{"key": "fusion", "value": "e2e"}]}]}), json!({}))
        .unwrap();
    let id = run["instances"][0]["instance_id"]
        .as_str()
        .unwrap()
        .to_string();
    let d = aws
        .call(
            "ec2",
            "DescribeInstances",
            &json!({"instance_ids": [id]}),
            json!({}),
        )
        .unwrap();
    assert_eq!(
        d["reservations"][0]["instances"][0]["instance_id"],
        json!(id),
        "{d}"
    );
    let t = aws
        .call(
            "ec2",
            "TerminateInstances",
            &json!({"instance_ids": [id]}),
            json!({}),
        )
        .unwrap();
    assert_eq!(
        t["terminating_instances"][0]["instance_id"],
        json!(id),
        "{t}"
    );
}

#[test]
fn rest_json_errors_are_read() {
    let aws = need_emulator!();
    let f = aws
        .call(
            "lambda",
            "Invoke",
            &json!({"function_name": "nope", "payload": "{}"}),
            json!({}),
        )
        .unwrap_err();
    assert!(f.not_found(), "{f}");
    let jobs = aws.call("batch", "DescribeJobs", &json!({"jobs": []}), json!({}));
    assert!(jobs.is_ok() || jobs.as_ref().unwrap_err().class == Class::Permanent);
    let unknown = aws
        .call("sqs", "SendMessage", &json!({"queue": "x"}), json!({}))
        .unwrap_err();
    assert!(unknown.words().contains("it takes no param `queue`"));
    assert!(call::known().contains(&"ecs:RunTask".to_string()));
}

#[test]
fn a_presigned_url_gets_the_object_with_no_keys() {
    let aws = need_emulator!();
    aws.s3(
        "S3 CreateBucket",
        "PUT",
        "fusion-presign",
        "",
        "",
        vec![],
        None,
        json!({}),
    )
    .unwrap();
    aws.call(
        "s3",
        "PutObject",
        &json!({"bucket": "fusion-presign", "key": "share/a b.txt", "body": "shared"}),
        json!({}),
    )
    .unwrap();
    let url = aws
        .presign("GET", "fusion-presign", "share/a b.txt", 300)
        .unwrap();
    assert!(url.contains("X-Amz-Signature="), "{url}");
    let got = real(&json!({"method": "GET", "url": url}));
    assert_eq!(got["status"], 200, "{got}");
    assert_eq!(got["body"], "shared");
}
