use std::cell::RefCell;
use std::rc::Rc;

use serde_json::{Value, json};

use super::*;
use crate::net;

type Log = Rc<RefCell<Vec<Value>>>;

/// Answers every call with `answer(req)` and keeps the requests.
fn standin(answer: impl Fn(&Value) -> Value + 'static) -> Log {
    let log: Log = Rc::default();
    let kept = log.clone();
    net::fake(move |req| {
        kept.borrow_mut().push(req.clone());
        answer(req)
    });
    log
}

fn ok(body: &str) -> Value {
    json!({"status": 200, "headers": {"x-amz-request-id": "r1"}, "body": body})
}

fn settings() -> Value {
    json!({"access_key_id": "AKID", "secret_access_key": "SECRET", "region": "eu-west-1"})
}

fn aws() -> Aws {
    let mut a = Aws::from_settings(&settings()).unwrap();
    a.time = Some(1_440_938_160);
    a
}

#[test]
fn settings_name_what_is_missing() {
    let e = Aws::from_settings(&json!({"access_key_id": "A", "region": "us-east-1"})).unwrap_err();
    assert!(e.words().contains("secret access key isn't set"), "{e}");
    let e =
        Aws::from_settings(&json!({"access_key_id": "A", "secret_access_key": "S"})).unwrap_err();
    assert!(e.words().contains("region"), "{e}");
    let a = Aws::from_settings(&json!({"access_key_id": "A", "secret_access_key": "S", "region": "r",
        "endpoint": "http://localhost:4566/", "s3_endpoint": "http://127.0.0.1:9000", "sqs_endpoint": ""}))
    .unwrap();
    assert_eq!(a.url("sqs"), "http://localhost:4566");
    assert_eq!(a.url("s3"), "http://127.0.0.1:9000");
    assert!(a.custom("lambda"));
}

#[test]
fn addresses_by_service_and_region() {
    let a = aws();
    assert_eq!(a.url("sqs"), "https://sqs.eu-west-1.amazonaws.com");
    assert_eq!(a.url("states"), "https://states.eu-west-1.amazonaws.com");
    assert_eq!(
        a.url("sagemaker"),
        "https://api.sagemaker.eu-west-1.amazonaws.com"
    );
    assert_eq!(a.url("iam"), "https://iam.amazonaws.com");
    let mut cn = aws();
    cn.region = "cn-north-1".into();
    assert_eq!(
        cn.url("lambda"),
        "https://lambda.cn-north-1.amazonaws.com.cn"
    );
    assert_eq!(
        a.s3_url("my-bucket", "a b/c.txt"),
        "https://my-bucket.s3.eu-west-1.amazonaws.com/a%20b/c.txt"
    );
    assert_eq!(
        a.s3_url("my.bucket", "k"),
        "https://s3.eu-west-1.amazonaws.com/my.bucket/k"
    );
    assert_eq!(a.s3_url("", ""), "https://s3.eu-west-1.amazonaws.com/");
    let mut local = aws();
    local.endpoint = "http://localhost:4566".into();
    assert_eq!(local.s3_url("b", "k"), "http://localhost:4566/b/k");
}

#[test]
fn json_protocol_signs_and_targets() {
    let log = standin(|_| ok(r#"{"MessageId":"m1"}"#));
    let out = aws()
        .json(
            "sqs",
            "AmazonSQS.SendMessage",
            "1.0",
            &json!({"QueueUrl": "q", "MessageBody": "hi"}),
        )
        .unwrap();
    assert_eq!(out["MessageId"], "m1");
    let req = &log.borrow()[0];
    assert_eq!(req["url"], "https://sqs.eu-west-1.amazonaws.com/");
    assert_eq!(req["headers"]["x-amz-target"], "AmazonSQS.SendMessage");
    assert_eq!(req["headers"]["content-type"], "application/x-amz-json-1.0");
    let auth = req["headers"]["authorization"].as_str().unwrap();
    assert!(
        auth.starts_with("AWS4-HMAC-SHA256 Credential=AKID/20150830/eu-west-1/sqs/aws4_request"),
        "{auth}"
    );
    assert!(auth.contains("SignedHeaders=content-type;host;x-amz-date;x-amz-target"));
    assert_eq!(
        serde_json::from_str::<Value>(req["body"].as_str().unwrap()).unwrap()["MessageBody"],
        "hi"
    );
}

#[test]
fn json_errors_come_back_classed() {
    standin(
        |_| json!({"status": 400, "headers": {}, "body": r#"{"__type":"com.amazonaws.sqs#ThrottlingException","message":"slow down"}"#}),
    );
    let f = aws()
        .json("sqs", "AmazonSQS.SendMessage", "1.0", &json!({}))
        .unwrap_err();
    assert_eq!(f.class, Class::RateLimited(error::THROTTLE_WAIT_S));
    assert_eq!(f.what, "sqs SendMessage");
}

#[test]
fn rest_json_sends_the_path_and_reads_headers() {
    let log = standin(
        |_| json!({"status": 200, "headers": {"x-amz-function-error": "Unhandled"}, "body": "{\"errorMessage\":\"boom\"}"}),
    );
    let a = aws()
        .rest_json(
            "lambda",
            "Lambda Invoke",
            Target {
                method: "POST",
                path: "/2015-03-31/functions/f/invocations",
            },
            Some(&json!({"x": 1})),
            vec![("x-amz-invocation-type".into(), "RequestResponse".into())],
        )
        .unwrap();
    assert_eq!(a.header("X-Amz-Function-Error"), "Unhandled");
    assert_eq!(a.json()["errorMessage"], "boom");
    let req = &log.borrow()[0];
    assert_eq!(
        req["url"],
        "https://lambda.eu-west-1.amazonaws.com/2015-03-31/functions/f/invocations"
    );
    assert_eq!(req["headers"]["content-type"], "application/json");
}

#[test]
fn query_protocol_encodes_the_form() {
    let log = standin(|_| {
        ok(
            "<PublishResponse><PublishResult><MessageId>m-9</MessageId></PublishResult></PublishResponse>",
        )
    });
    let x = aws()
        .query(
            "sns",
            "2010-03-31",
            "Publish",
            &[
                ("TopicArn".into(), "arn:aws:sns:eu-west-1:1:t".into()),
                ("Message".into(), "a b&c".into()),
            ],
        )
        .unwrap();
    assert_eq!(x.text_at(&["PublishResult", "MessageId"]), Some("m-9"));
    let body = log.borrow()[0]["body"].as_str().unwrap().to_string();
    assert_eq!(
        body,
        "Action=Publish&Version=2010-03-31&TopicArn=arn%3Aaws%3Asns%3Aeu-west-1%3A1%3At&Message=a%20b%26c"
    );
    assert_eq!(
        members("Ids", &["a".into(), "b".into()]),
        [
            ("Ids.member.1".into(), "a".into()),
            ("Ids.member.2".into(), "b".into())
        ]
    );
}

#[test]
fn s3_streams_files_unsigned() {
    let log = standin(|_| json!({"status": 200, "headers": {"etag": "\"e\""}, "saved": 12}));
    let a = aws()
        .s3(
            "S3 GetObject",
            "GET",
            "b",
            "x/y.wav",
            "",
            vec![],
            None,
            json!({"save_to": "/work/y.wav"}),
        )
        .unwrap();
    assert_eq!(a.saved, Some(12));
    assert_eq!(a.header("ETag"), "\"e\"");
    let req = &log.borrow()[0];
    assert_eq!(req["save_to"], "/work/y.wav");
    assert_eq!(req["headers"]["x-amz-content-sha256"], "UNSIGNED-PAYLOAD");
    assert!(req.get("body").is_none());
}

#[test]
fn s3_errors_say_what_to_check() {
    standin(
        |_| json!({"status": 404, "headers": {}, "body": "<Error><Code>NoSuchBucket</Code><Message>The specified bucket does not exist</Message></Error>"}),
    );
    let f = aws()
        .s3(
            "S3 ListObjectsV2",
            "GET",
            "nope",
            "",
            "list-type=2",
            vec![],
            None,
            json!({}),
        )
        .unwrap_err();
    assert!(f.not_found());
    assert_eq!(
        f.words(),
        "S3 ListObjectsV2: AWS answered NoSuchBucket (HTTP 404): The specified bucket does not exist (check the bucket's name and region)"
    );
}

#[test]
fn a_role_is_assumed_and_used() {
    let log = standin(|req| {
        if req["url"].as_str().unwrap().contains("sts.") {
            ok(
                "<AssumeRoleResponse><AssumeRoleResult><Credentials><AccessKeyId>ASIATEMP</AccessKeyId>\
                <SecretAccessKey>tempsecret</SecretAccessKey><SessionToken>tok</SessionToken>\
                <Expiration>2030-01-01T00:00:00Z</Expiration></Credentials></AssumeRoleResult></AssumeRoleResponse>",
            )
        } else {
            ok("{}")
        }
    });
    let mut s = settings();
    s["assume_role_arn"] = json!("arn:aws:iam::123456789012:role/fusion-nodes");
    s["external_id"] = json!("ext-1");
    let job = json!({"settings": s});
    let a = Aws::from_job(&job).unwrap();
    assert_eq!(a.keys.access, "ASIATEMP");
    a.json(
        "states",
        "AWSStepFunctions.ListStateMachines",
        "1.0",
        &json!({}),
    )
    .unwrap();
    let reqs = log.borrow();
    let form = reqs[0]["body"].as_str().unwrap();
    assert!(form.starts_with("Action=AssumeRole&Version=2011-06-15&RoleArn=arn%3Aaws%3Aiam%3A%3A123456789012%3Arole%2Ffusion-nodes"), "{form}");
    assert!(form.contains("ExternalId=ext-1"));
    assert!(
        reqs[0]["headers"]["authorization"]
            .as_str()
            .unwrap()
            .contains("Credential=AKID/")
    );
    assert_eq!(reqs[1]["headers"]["x-amz-security-token"], "tok");
    assert!(
        reqs[1]["headers"]["authorization"]
            .as_str()
            .unwrap()
            .contains("Credential=ASIATEMP/")
    );
}

#[test]
fn a_refused_role_says_what_to_allow() {
    standin(
        |_| json!({"status": 403, "headers": {}, "body": "<ErrorResponse><Error><Code>AccessDenied</Code><Message>not authorized</Message></Error></ErrorResponse>"}),
    );
    let f = sts::assume_role(&aws(), "arn:aws:iam::1:role/r", "s", "", 3600).unwrap_err();
    assert!(f.hint.contains("sts:AssumeRole"), "{f}");
    let bad = sts::assume_role(&aws(), "role/r", "s", "", 3600).unwrap_err();
    assert!(bad.words().contains("isn't a role's ARN"));
}

#[test]
fn whoami_reads_the_identity() {
    standin(|_| {
        ok(
            "<GetCallerIdentityResponse xmlns=\"https://sts.amazonaws.com/doc/2011-06-15/\"><GetCallerIdentityResult>\
            <Arn>arn:aws:iam::123:user/fusion</Arn><UserId>U</UserId><Account>123</Account>\
            </GetCallerIdentityResult></GetCallerIdentityResponse>",
        )
    });
    assert_eq!(
        sts::whoami(&aws()).unwrap(),
        (
            "arn:aws:iam::123:user/fusion".to_string(),
            "123".to_string()
        )
    );
}

#[test]
fn iam_signs_in_us_east_1() {
    let log = standin(|_| ok("<GetRoleResponse/>"));
    aws()
        .query(
            "iam",
            "2010-05-08",
            "GetRole",
            &[("RoleName".into(), "r".into())],
        )
        .unwrap();
    let auth = log.borrow()[0]["headers"]["authorization"]
        .as_str()
        .unwrap()
        .to_string();
    assert!(auth.contains("/us-east-1/iam/aws4_request"), "{auth}");
}

#[test]
fn call_writes_rest_xml_and_reads_headers() {
    let log = standin(
        |_| json!({"status": 200, "headers": {"etag": "\"abc\"", "x-amz-version-id": "v1"}, "body": ""}),
    );
    let out = aws()
        .call(
            "s3",
            "PutObject",
            &json!({"bucket": "b", "key": "a b/c.txt", "content_type": "text/plain",
                    "metadata": {"from": "fusion"}, "body": "hi"}),
            json!({}),
        )
        .unwrap();
    assert_eq!(out["e_tag"], "\"abc\"");
    assert_eq!(out["version_id"], "v1");
    let req = &log.borrow()[0];
    assert_eq!(req["method"], "PUT");
    assert_eq!(
        req["url"],
        "https://b.s3.eu-west-1.amazonaws.com/a%20b/c.txt?x-id=PutObject"
    );
    assert_eq!(req["headers"]["content-type"], "text/plain");
    assert_eq!(req["headers"]["x-amz-meta-from"], "fusion");
    assert_eq!(req["body"], "hi");
}

#[test]
fn call_streams_a_file_instead_of_a_body() {
    let log = standin(|_| json!({"status": 200, "headers": {}, "saved": 3}));
    let out = aws()
        .call(
            "s3",
            "GetObject",
            &json!({"Bucket": "b", "Key": "k"}),
            json!({"save_to": "/work/k"}),
        )
        .unwrap();
    assert_eq!(out["body"]["saved"], 3);
    assert_eq!(log.borrow()[0]["save_to"], "/work/k");
}

#[test]
fn call_reads_an_s3_listing() {
    standin(|_| {
        ok(
            "<ListBucketResult><Name>b</Name><KeyCount>2</KeyCount><IsTruncated>false</IsTruncated>\
            <Contents><Key>a</Key><Size>3</Size></Contents><Contents><Key>b</Key><Size>4</Size></Contents>\
            <CommonPrefixes><Prefix>p/</Prefix></CommonPrefixes></ListBucketResult>",
        )
    });
    let out = aws()
        .call(
            "s3",
            "ListObjectsV2",
            &json!({"bucket": "b", "prefix": "x/", "max_keys": 2}),
            json!({}),
        )
        .unwrap();
    assert_eq!(out["key_count"], 2);
    assert_eq!(out["is_truncated"], false);
    assert_eq!(out["contents"][1]["key"], "b");
    assert_eq!(out["contents"][1]["size"], 4);
    assert_eq!(out["common_prefixes"][0]["prefix"], "p/");
}

#[test]
fn call_writes_rest_json_labels_headers_and_payload() {
    let log = standin(|_| {
        json!({"status": 200, "headers": {"x-amz-function-error": "Unhandled", "x-amz-executed-version": "$LATEST"},
               "body": "{\"errorMessage\":\"boom\"}"})
    });
    let out = aws()
        .call(
            "lambda",
            "Invoke",
            &json!({"function_name": "my fn", "invocation_type": "RequestResponse", "log_type": "Tail",
                    "qualifier": "live", "payload": {"x": 1}}),
            json!({}),
        )
        .unwrap();
    assert_eq!(out["status_code"], 200);
    assert_eq!(out["function_error"], "Unhandled");
    assert_eq!(out["payload"], "{\"errorMessage\":\"boom\"}");
    let req = &log.borrow()[0];
    assert_eq!(
        req["url"],
        "https://lambda.eu-west-1.amazonaws.com/2015-03-31/functions/my%20fn/invocations?Qualifier=live"
    );
    assert_eq!(req["headers"]["x-amz-invocation-type"], "RequestResponse");
    assert_eq!(req["headers"]["x-amz-log-type"], "Tail");
    assert_eq!(req["body"], "{\"x\":1}");
}

#[test]
fn call_writes_json_with_aws_names_and_reads_snake_case() {
    let log = standin(|_| ok(r#"{"executionArn":"arn:x","startDate":1.7E9}"#));
    let out = aws()
        .call(
            "sfn",
            "StartExecution",
            &json!({"state_machine_arn": "arn:sm", "Input": "{}"}),
            json!({}),
        )
        .unwrap();
    assert_eq!(out["execution_arn"], "arn:x");
    let req = &log.borrow()[0];
    assert_eq!(
        req["headers"]["x-amz-target"],
        "AWSStepFunctions.StartExecution"
    );
    let body: Value = serde_json::from_str(req["body"].as_str().unwrap()).unwrap();
    assert_eq!(body, json!({"stateMachineArn": "arn:sm", "input": "{}"}));
}

#[test]
fn call_flattens_query_lists_and_maps() {
    let log = standin(|_| {
        ok(
            "<PublishResponse><PublishResult><MessageId>m</MessageId></PublishResult></PublishResponse>",
        )
    });
    aws()
        .call(
            "sns",
            "Publish",
            &json!({"topic_arn": "t", "message": "m",
                    "message_attributes": {"kind": {"data_type": "String", "string_value": "audio"}}}),
            json!({}),
        )
        .unwrap();
    let form = log.borrow()[0]["body"].as_str().unwrap().to_string();
    assert!(
        form.contains("MessageAttributes.entry.1.Name=kind"),
        "{form}"
    );
    assert!(
        form.contains("MessageAttributes.entry.1.Value.DataType=String"),
        "{form}"
    );
    assert!(
        form.contains("MessageAttributes.entry.1.Value.StringValue=audio"),
        "{form}"
    );

    let log = standin(|_| {
        ok(
            "<DescribeInstancesResponse><reservationSet><item><instancesSet>\
            <item><instanceId>i-1</instanceId><instanceState><name>running</name></instanceState></item>\
            </instancesSet></item></reservationSet></DescribeInstancesResponse>",
        )
    });
    let out = aws()
        .call(
            "ec2",
            "DescribeInstances",
            &json!({"instance_ids": ["i-1", "i-2"]}),
            json!({}),
        )
        .unwrap();
    let form = log.borrow()[0]["body"].as_str().unwrap().to_string();
    assert!(form.contains("InstanceId.1=i-1&InstanceId.2=i-2"), "{form}");
    assert_eq!(out["reservations"][0]["instances"][0]["instance_id"], "i-1");
    assert_eq!(
        out["reservations"][0]["instances"][0]["state"]["name"],
        "running"
    );
}

#[test]
fn call_refuses_what_it_does_not_know() {
    standin(|_| ok("{}"));
    let a = aws();
    let f = a
        .call("sqs", "SendMessage", &json!({"queue": 1}), json!({}))
        .unwrap_err();
    assert!(
        f.words()
            .contains("it takes no param `queue` (it takes: queue_url"),
        "{f}"
    );
    let f = a
        .call("sqs", "PurgeEverything", &json!({}), json!({}))
        .unwrap_err();
    assert!(f.words().contains("doesn't know this operation"));
    let f = a
        .call("s3", "GetObject", &json!({"key": "k"}), json!({}))
        .unwrap_err();
    assert!(f.words().contains("`bucket` is needed"), "{f}");
    let f = a
        .call(
            "sqs",
            "SendMessage",
            &json!({"queue_url": "q", "message_attributes": {"a": {"nope": 1}}}),
            json!({}),
        )
        .unwrap_err();
    assert!(f.words().contains("no field `nope`"), "{f}");
}
