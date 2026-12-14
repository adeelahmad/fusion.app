//! `lambda_invoke`: a Lambda function run with an event, its answer as the node's result.

use fusion_compute_kit::aws::{Aws, Class, Fault};
use serde_json::{Value, json};

use super::{need, outputs, pass, text};

/// The event: the `payload` input when wired, else the `payload` param (JSON or text), else `{}`.
fn event(job: &Value) -> String {
    match (&job["inputs"]["payload"], &job["params"]["payload"]) {
        (Value::Null, Value::Null) => "{}".into(),
        (Value::Null, Value::String(s)) if s.trim().is_empty() => "{}".into(),
        (Value::Null, Value::String(s)) => s.clone(),
        (Value::Null, p) => p.to_string(),
        (Value::String(s), _) => s.clone(),
        (i, _) => i.to_string(),
    }
}

/// Lambda's log tail (base64 in a header) as text.
fn log_tail(b64: &str) -> String {
    let mut out = Vec::new();
    let mut buf = 0u32;
    let mut bits = 0;
    for c in b64.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'+' => 62,
            b'/' => 63,
            _ => continue,
        };
        buf = (buf << 6) | u32::from(v);
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((buf >> bits) as u8);
            buf &= (1 << bits) - 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

pub fn invoke(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "Lambda invoke";
    let function = need(job, "function_name", what)?;
    let mut p = json!({"function_name": function, "payload": event(job)});
    pass(
        job,
        &["qualifier", "invocation_type", "client_context"],
        &mut p,
    );
    let tail = matches!(text(job, "log_type"), "Tail" | "tail");
    if tail {
        p["log_type"] = json!("Tail");
    }
    let a = aws.call("lambda", "Invoke", &p, json!({}))?;
    let body = a["payload"].as_str().unwrap_or("").to_string();
    let result = serde_json::from_str::<Value>(&body).unwrap_or(Value::String(body.clone()));
    let log = log_tail(a["log_result"].as_str().unwrap_or(""));
    if let Some(kind) = a["function_error"].as_str().filter(|e| !e.is_empty()) {
        let error_type = result["errorType"].as_str().unwrap_or(kind);
        let message = result["errorMessage"].as_str().unwrap_or(&body);
        let mut f = Fault::setup(
            what,
            format!("the function {function} failed: {error_type}: {message}"),
        );
        // a function that ran out of time may do better on another try; its own error, not
        if error_type.contains("Timeout") || message.contains("Task timed out") {
            f.class = Class::Transient;
        }
        if !log.is_empty() {
            let t = log.trim();
            let start = t.char_indices().rev().nth(399).map_or(0, |(i, _)| i);
            f.hint = format!("the end of its log: {}", &t[start..]);
        }
        return Err(f);
    }
    Ok(outputs(json!({
        "result": result,
        "status": a["status_code"],
        "log": log,
        "version": a["executed_version"],
    })))
}

#[cfg(test)]
mod tests {
    #[test]
    fn decodes_the_log_tail() {
        assert_eq!(
            super::log_tail("U1RBUlQgUmVxdWVzdElkOiAx"),
            "START RequestId: 1"
        );
        assert_eq!(super::log_tail(""), "");
    }
}
