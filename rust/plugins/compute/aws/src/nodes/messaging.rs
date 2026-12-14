//! `sqs_send`, `sqs_receive`, `sqs_delete`, `sns_publish`, `events_put`: queues, topics and event buses.

use fusion_compute_kit::aws::{Aws, Class, Fault};
use serde_json::{Map, Value, json};

use super::{need, outputs, pass, text};

/// The message: the `body` input when wired (text as is, anything else as JSON), else the `param` param, else the
/// item (`{"resource": ...}`) as JSON, so a flow can say "this item is done" with no settings.
fn message(job: &Value, param: &str) -> String {
    match &job["inputs"]["body"] {
        Value::String(s) if !s.trim().is_empty() => return s.clone(),
        Value::Null | Value::String(_) => {}
        v => return v.to_string(),
    }
    match &job["params"][param] {
        Value::String(s) if !s.trim().is_empty() => s.clone(),
        Value::Null | Value::String(_) => json!({"resource": job["resource"]}).to_string(),
        v => v.to_string(),
    }
}

/// Message attributes: AWS's own form (`{"k": {"DataType": .., "StringValue": ..}}`) as it is, and the plain
/// form (`{"k": "text"}`, `{"k": 3}`) made into it.
fn attributes(job: &Value) -> Option<Value> {
    let given = job["params"]["message_attributes"].as_object()?;
    let mut out = Map::new();
    for (k, v) in given {
        let a = match v {
            Value::Object(_) => v.clone(),
            Value::Number(n) => json!({"DataType": "Number", "StringValue": n.to_string()}),
            Value::String(s) => json!({"DataType": "String", "StringValue": s}),
            Value::Bool(b) => json!({"DataType": "String", "StringValue": b.to_string()}),
            _ => json!({"DataType": "String", "StringValue": v.to_string()}),
        };
        out.insert(k.clone(), a);
    }
    (!out.is_empty()).then_some(Value::Object(out))
}

/// The queue's URL: `queue_url`, or `queue_name` looked up (with `queue_owner_aws_account_id` for another
/// account's queue).
fn queue(aws: &Aws, job: &Value, what: &str) -> Result<String, Fault> {
    let url = text(job, "queue_url");
    if !url.is_empty() {
        return Ok(url.to_string());
    }
    let name = text(job, "queue_name");
    if name.is_empty() {
        return Err(Fault::setup(
            what,
            "the queue isn't set: set `queue_url` (or `queue_name`) on the node",
        ));
    }
    let mut p = json!({"queue_name": name});
    pass(job, &["queue_owner_aws_account_id"], &mut p);
    let a = aws.call("sqs", "GetQueueUrl", &p, json!({}))?;
    match a["queue_url"].as_str() {
        Some(u) if !u.is_empty() => Ok(u.to_string()),
        _ => Err(Fault::setup(what, format!("SQS gave no URL for {name}"))),
    }
}

pub fn sqs_send(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "SQS send";
    let url = queue(aws, job, what)?;
    let mut p = json!({"queue_url": url, "message_body": message(job, "message_body")});
    pass(
        job,
        &[
            "delay_seconds",
            "message_group_id",
            "message_deduplication_id",
        ],
        &mut p,
    );
    if let Some(a) = attributes(job) {
        p["message_attributes"] = a;
    }
    let a = aws.call("sqs", "SendMessage", &p, json!({}))?;
    Ok(outputs(json!({"message": {
        "queue_url": url, "message_id": a["message_id"],
        "sequence_number": a["sequence_number"], "md5_of_message_body": a["md5_of_message_body"],
    }})))
}

pub fn sqs_receive(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "SQS receive";
    let url = queue(aws, job, what)?;
    let mut p = json!({
        "queue_url": url,
        "max_number_of_messages": job["params"]["max_number_of_messages"].as_u64().unwrap_or(1).clamp(1, 10),
        "message_attribute_names": ["All"],
    });
    if let Some(w) = job["params"]["wait_time_seconds"].as_u64() {
        p["wait_time_seconds"] = json!(w.min(20));
    }
    pass(
        job,
        &["visibility_timeout", "receive_request_attempt_id"],
        &mut p,
    );
    let a = aws.call("sqs", "ReceiveMessage", &p, json!({}))?;
    let messages: Vec<Value> = a["messages"].as_array().cloned().unwrap_or_default();
    if job["params"]["delete"] == true {
        for m in &messages {
            aws.call(
                "sqs",
                "DeleteMessage",
                &json!({"queue_url": url, "receipt_handle": m["receipt_handle"]}),
                json!({}),
            )?;
        }
    }
    let bodies: Vec<Value> = messages
        .iter()
        .map(|m| {
            let b = m["body"].as_str().unwrap_or("");
            serde_json::from_str(b).unwrap_or_else(|_| json!(b))
        })
        .collect();
    let handles: Vec<Value> = messages
        .iter()
        .map(|m| m["receipt_handle"].clone())
        .collect();
    Ok(outputs(json!({
        "messages": messages, "bodies": bodies, "receipt_handles": handles,
        "count": bodies.len(), "queue_url": url,
    })))
}

pub fn sqs_delete(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "SQS delete";
    let url = queue(aws, job, what)?;
    // several at once: the `receipt_handles` Receive from an SQS queue gives, once the work on them is done
    if let Some(list) = job["inputs"]["receipt_handles"].as_array() {
        let mut done = Vec::new();
        for h in list.iter().filter_map(Value::as_str) {
            aws.call(
                "sqs",
                "DeleteMessage",
                &json!({"queue_url": url, "receipt_handle": h}),
                json!({}),
            )?;
            done.push(h);
        }
        return Ok(outputs(
            json!({"deleted": {"queue_url": url, "receipt_handles": done, "count": done.len()}}),
        ));
    }
    let handle = need(job, "receipt_handle", what)?;
    aws.call(
        "sqs",
        "DeleteMessage",
        &json!({"queue_url": url, "receipt_handle": handle}),
        json!({}),
    )?;
    Ok(outputs(
        json!({"deleted": {"queue_url": url, "receipt_handle": handle}}),
    ))
}

pub fn sns_publish(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "SNS publish";
    let mut p = json!({"message": message(job, "message")});
    pass(
        job,
        &[
            "topic_arn",
            "target_arn",
            "phone_number",
            "subject",
            "message_structure",
            "message_group_id",
            "message_deduplication_id",
        ],
        &mut p,
    );
    if p.get("topic_arn").is_none()
        && p.get("target_arn").is_none()
        && p.get("phone_number").is_none()
    {
        return Err(Fault::setup(
            what,
            "where to publish isn't set: set `topic_arn` (or `target_arn`, `phone_number`) on the node",
        ));
    }
    if let Some(a) = attributes(job) {
        p["message_attributes"] = a;
    }
    let a = aws.call("sns", "Publish", &p, json!({}))?;
    Ok(outputs(json!({"message": {
        "message_id": a["message_id"], "sequence_number": a["sequence_number"],
    }})))
}

pub fn events_put(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "EventBridge put";
    // detail must be a JSON object: text that isn't one is wrapped as {"text": ...}
    let detail = {
        let m = message(job, "detail");
        match serde_json::from_str::<Value>(&m) {
            Ok(Value::Object(_)) => m,
            _ => json!({"text": m}).to_string(),
        }
    };
    let source = match text(job, "source") {
        "" => "fusion",
        s => s,
    };
    let detail_type = match text(job, "detail_type") {
        "" => "Fusion item",
        s => s,
    };
    let mut entry = json!({"source": source, "detail_type": detail_type, "detail": detail});
    pass(
        job,
        &["event_bus_name", "resources", "trace_header"],
        &mut entry,
    );
    let a = aws.call(
        "eventbridge",
        "PutEvents",
        &json!({"entries": [entry]}),
        json!({}),
    )?;
    let e = &a["entries"][0];
    if let Some(code) = e["error_code"].as_str().filter(|c| !c.is_empty()) {
        let mut f = Fault::setup(
            what,
            format!(
                "EventBridge refused the event: {code}: {}",
                e["error_message"].as_str().unwrap_or("")
            ),
        );
        if code.contains("Throttl") || code.contains("InternalFailure") {
            f.class = Class::Transient;
        }
        return Err(f);
    }
    Ok(outputs(
        json!({"event": {"event_id": e["event_id"], "source": source, "detail_type": detail_type}}),
    ))
}
