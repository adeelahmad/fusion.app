//! `batch_submit`, `ecs_run_task`: a container job on AWS Batch or an ECS (Fargate) task, started and (when
//! asked) waited for until it ends. Cancelling the run doesn't stop the job on AWS: give it a timeout.

use fusion_compute_kit::aws::{Aws, Class, Fault};
use fusion_compute_kit::job::pending;
use serde_json::{Value, json};

use super::{fill, need, outputs, pass, text, value};

/// How often a waited-for job or task is looked at, in seconds.
pub const POLL_S: u64 = 30;

pub fn batch_submit(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "Batch submit";
    if let Some(id) = job["checkpoint"]["job_id"].as_str() {
        return batch_check(aws, id, what);
    }
    let queue = need(job, "job_queue", what)?;
    let definition = need(job, "job_definition", what)?;
    let name = match text(job, "job_name") {
        "" => "fusion-{id}".to_string(),
        n => n.to_string(),
    };
    // Batch allows letters, digits, - and _ (up to 128)
    let name: String = fill(&name, job)
        .chars()
        .map(|c| {
            if c.is_ascii_alphanumeric() || c == '-' || c == '_' {
                c
            } else {
                '-'
            }
        })
        .take(128)
        .collect();
    let mut p = json!({"job_name": name, "job_queue": queue, "job_definition": definition});
    if let Some(Value::Object(o)) = value(job, "parameters") {
        p["parameters"] = Value::Object(o);
    }
    pass(
        job,
        &[
            "container_overrides",
            "array_properties",
            "retry_strategy",
            "timeout",
            "tags",
            "share_identifier",
            "scheduling_priority_override",
        ],
        &mut p,
    );
    let a = aws.call("batch", "SubmitJob", &p, json!({}))?;
    let id = a["job_id"].as_str().unwrap_or("").to_string();
    if job["params"]["wait"] == true && !id.is_empty() {
        return Ok(pending(json!({"job_id": id}), POLL_S));
    }
    Ok(outputs(json!({
        "job_id": id, "job_arn": a["job_arn"], "job_name": a["job_name"], "status": "SUBMITTED",
    })))
}

fn batch_check(aws: &Aws, id: &str, what: &str) -> Result<Value, Fault> {
    let a = aws.call("batch", "DescribeJobs", &json!({"jobs": [id]}), json!({}))?;
    let j = &a["jobs"][0];
    let status = j["status"].as_str().unwrap_or("");
    match status {
        "SUCCEEDED" => Ok(outputs(json!({
            "job_id": id, "job_arn": j["job_arn"], "job_name": j["job_name"], "status": status,
            "exit_code": j["container"]["exit_code"], "log_stream": j["container"]["log_stream_name"],
            "started_at": j["started_at"], "stopped_at": j["stopped_at"],
        }))),
        "FAILED" => {
            let mut f = Fault::setup(
                what,
                format!(
                    "the Batch job {id} failed: {}",
                    j["status_reason"].as_str().unwrap_or("no reason given")
                ),
            );
            if let Some(s) = j["container"]["log_stream_name"].as_str() {
                f.hint = format!("its log stream: {s}");
            }
            Err(f)
        }
        "" => Err(Fault::setup(what, format!("Batch has no job {id}"))),
        _ => Ok(pending(json!({"job_id": id}), POLL_S)),
    }
}

pub fn ecs_run_task(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "ECS run task";
    if let Some(arns) = job["checkpoint"]["task_arns"].as_array() {
        let cluster = job["checkpoint"]["cluster"].as_str().unwrap_or("");
        return ecs_check(aws, cluster, arns, what);
    }
    let definition = need(job, "task_definition", what)?;
    let cluster = text(job, "cluster");
    let launch = match text(job, "launch_type") {
        "" => "FARGATE",
        l => l,
    };
    let mut p = json!({"task_definition": definition, "count": job["params"]["count"].as_u64().unwrap_or(1).clamp(1, 10)});
    if !cluster.is_empty() {
        p["cluster"] = json!(cluster);
    }
    if job["params"]["capacity_provider_strategy"].is_array() {
        pass(job, &["capacity_provider_strategy"], &mut p);
    } else {
        p["launch_type"] = json!(launch);
    }
    pass(
        job,
        &[
            "network_configuration",
            "overrides",
            "platform_version",
            "started_by",
            "group",
            "tags",
            "enable_execute_command",
            "propagate_tags",
        ],
        &mut p,
    );
    let a = aws.call("ecs", "RunTask", &p, json!({}))?;
    if let Some(f) = a["failures"].as_array().and_then(|f| f.first()) {
        let mut fault = Fault::setup(
            what,
            format!(
                "ECS couldn't start the task: {} {}",
                f["reason"].as_str().unwrap_or(""),
                f["detail"].as_str().unwrap_or("")
            )
            .trim()
            .to_string(),
        );
        // no room right now (RESOURCE:CPU, capacity): another try may find some
        if f["reason"]
            .as_str()
            .is_some_and(|r| r.starts_with("RESOURCE") || r.contains("capacity"))
        {
            fault.class = Class::Transient;
        }
        return Err(fault);
    }
    let arns: Vec<Value> = a["tasks"]
        .as_array()
        .into_iter()
        .flatten()
        .map(|t| t["task_arn"].clone())
        .collect();
    if job["params"]["wait"] == true && !arns.is_empty() {
        return Ok(pending(
            json!({"task_arns": arns, "cluster": cluster}),
            POLL_S,
        ));
    }
    Ok(outputs(
        json!({"task_arns": arns, "status": "PROVISIONING", "cluster": cluster}),
    ))
}

fn ecs_check(aws: &Aws, cluster: &str, arns: &[Value], what: &str) -> Result<Value, Fault> {
    let mut p = json!({"tasks": arns});
    if !cluster.is_empty() {
        p["cluster"] = json!(cluster);
    }
    let a = aws.call("ecs", "DescribeTasks", &p, json!({}))?;
    let tasks: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
    if tasks.iter().any(|t| t["last_status"] != "STOPPED") || tasks.is_empty() {
        return Ok(pending(
            json!({"task_arns": arns, "cluster": cluster}),
            POLL_S,
        ));
    }
    let mut exit_codes = Vec::new();
    for t in &tasks {
        for c in t["containers"].as_array().into_iter().flatten() {
            let code = c["exit_code"].as_i64();
            exit_codes.push(json!({"name": c["name"], "exit_code": code}));
            // a container that never ran, or ended with a code other than 0, fails the node
            if code != Some(0) {
                return Err(Fault::setup(
                    what,
                    format!(
                        "the task's container {} ended {}: {}",
                        c["name"].as_str().unwrap_or(""),
                        code.map_or("without an exit code".to_string(), |n| format!(
                            "with code {n}"
                        )),
                        c["reason"]
                            .as_str()
                            .or(t["stopped_reason"].as_str())
                            .unwrap_or("no reason given")
                    ),
                ));
            }
        }
    }
    Ok(outputs(json!({
        "task_arns": arns, "status": "STOPPED", "cluster": cluster, "exit_codes": exit_codes,
        "stopped_reason": tasks[0]["stopped_reason"],
    })))
}
