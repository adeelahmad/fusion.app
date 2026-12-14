//! `sfn_start`, `sfn_describe`: Step Functions executions, started and (when asked) waited for.

use fusion_compute_kit::aws::{Aws, Fault};
use fusion_compute_kit::job::pending;
use serde_json::{Value, json};

use super::{fill, need, outputs, pass, text, value};

/// How often a waited-for execution is looked at, in seconds.
pub const POLL_S: u64 = 15;

/// An execution's answer as the node's outputs, or its failure as the node's error.
fn finished(what: &str, d: &Value) -> Result<Value, Fault> {
    let status = d["status"].as_str().unwrap_or("");
    if matches!(status, "FAILED" | "TIMED_OUT" | "ABORTED") {
        let mut f = Fault::setup(
            what,
            format!(
                "the execution ended {status}: {} {}",
                d["error"].as_str().unwrap_or(""),
                d["cause"].as_str().unwrap_or("")
            )
            .trim()
            .to_string(),
        );
        f.hint = format!("its ARN: {}", d["execution_arn"].as_str().unwrap_or(""));
        return Err(f);
    }
    let raw = d["output"].as_str().unwrap_or("");
    let output = serde_json::from_str::<Value>(raw).unwrap_or_else(|_| json!(raw));
    Ok(outputs(json!({
        "execution_arn": d["execution_arn"], "status": status, "output": output,
        "start_date": d["start_date"], "stop_date": d["stop_date"],
        "error": d["error"], "cause": d["cause"],
    })))
}

fn describe_arn(aws: &Aws, arn: &str) -> Result<Value, Fault> {
    aws.call(
        "sfn",
        "DescribeExecution",
        &json!({"execution_arn": arn}),
        json!({}),
    )
}

pub fn start(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "Step Functions start";
    // called again while waiting: look at the execution the checkpoint names
    if let Some(arn) = job["checkpoint"]["execution_arn"].as_str() {
        let d = describe_arn(aws, arn)?;
        if d["status"] == "RUNNING" || d["status"] == "PENDING_REDRIVE" {
            return Ok(pending(json!({"execution_arn": arn}), POLL_S));
        }
        return finished(what, &d);
    }
    let machine = need(job, "state_machine_arn", what)?;
    let input = match value(job, "input") {
        Some(Value::String(s)) => s,
        Some(v) => v.to_string(),
        None => json!({"resource": job["resource"]}).to_string(),
    };
    let mut p = json!({"state_machine_arn": machine, "input": input});
    let name = text(job, "name");
    if !name.is_empty() {
        p["name"] = json!(fill(name, job));
    }
    pass(job, &["trace_header"], &mut p);
    let a = aws.call("sfn", "StartExecution", &p, json!({}))?;
    let arn = a["execution_arn"].as_str().unwrap_or("").to_string();
    if job["params"]["wait"] == true && !arn.is_empty() {
        return Ok(pending(json!({"execution_arn": arn}), POLL_S));
    }
    Ok(outputs(json!({
        "execution_arn": arn, "status": "RUNNING", "start_date": a["start_date"],
    })))
}

pub fn describe(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "Step Functions describe";
    let arn = need(job, "execution_arn", what)?;
    let d = describe_arn(aws, arn)?;
    if d["status"] == "RUNNING" {
        return Ok(outputs(json!({
            "execution_arn": arn, "status": "RUNNING", "start_date": d["start_date"],
        })));
    }
    finished(what, &d)
}
