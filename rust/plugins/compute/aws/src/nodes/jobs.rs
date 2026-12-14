//! `batch_submit`, `ecs_run_task`: a container job on AWS Batch or an ECS (Fargate) task, started and (when
//! asked) waited for until it ends. Both bill by the hour, so each quotes first and starts only when called again,
//! is metered while waited for, and is stopped when the cost layer says so (ADR-112). Cancelling the run doesn't stop
//! the job on AWS: give it a timeout.

use fusion_compute_kit::aws::{Aws, Class, Fault};
use serde_json::{Value, json};

use super::meter::{self, Meter};
use super::{fill, need, outputs, pass, text, value};

/// How often a waited-for job or task is looked at, in seconds.
pub const POLL_S: u64 = 30;

pub fn batch_submit(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "Batch submit";
    let queue = need(job, "job_queue", what)?;
    // its price is the compute environment's, which Batch doesn't say: the node's own, else unknown (0)
    let t = &job["params"]["timeout"];
    let timeout_h = t["attempt_duration_seconds"]
        .as_f64()
        .or(t["attemptDurationSeconds"].as_f64())
        .map(|s| s / 3600.0);
    let m = Meter {
        key: "batch".into(),
        service: format!("aws:batch:{queue}"),
        usd_per_hour: meter::price(job, None),
        hours: meter::hours(job, timeout_h.unwrap_or(1.0)),
        what: format!("Batch job on the queue {queue}"),
    };
    if let Some(id) = job["checkpoint"]["job_id"].as_str() {
        if let Some(why) = meter::stop_asked(job) {
            aws.call(
                "batch",
                "TerminateJob",
                &json!({"job_id": id, "reason": format!("stopped by Fusion: {why}")}),
                json!({}),
            )?;
            return Err(meter::stopped(what, &format!("the Batch job {id}"), why));
        }
        return batch_check(aws, id, what, &m);
    }
    if meter::first(job) {
        return Ok(m.quote(json!({})));
    }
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
        return Ok(m.running(json!({"job_id": id}), POLL_S));
    }
    Ok(meter::booked(
        outputs(json!({
            "job_id": id, "job_arn": a["job_arn"], "job_name": a["job_name"], "status": "SUBMITTED",
        })),
        &m,
    ))
}

fn batch_check(aws: &Aws, id: &str, what: &str, m: &Meter) -> Result<Value, Fault> {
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
        _ => Ok(m.running(json!({"job_id": id}), POLL_S)),
    }
}

pub fn ecs_run_task(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "ECS run task";
    let definition = need(job, "task_definition", what)?;
    let count = job["params"]["count"].as_u64().unwrap_or(1).clamp(1, 10);
    let m = ecs_meter(aws, job, definition, count);
    if let Some(arns) = job["checkpoint"]["task_arns"].as_array() {
        let cluster = job["checkpoint"]["cluster"].as_str().unwrap_or("");
        if let Some(why) = meter::stop_asked(job) {
            for arn in arns {
                let mut p = json!({"task": arn, "reason": format!("stopped by Fusion: {why}")});
                if !cluster.is_empty() {
                    p["cluster"] = json!(cluster);
                }
                aws.call("ecs", "StopTask", &p, json!({}))?;
            }
            return Err(meter::stopped(what, "the ECS task", why));
        }
        return ecs_check(aws, cluster, arns, what, &m);
    }
    if meter::first(job) {
        return Ok(m.quote(json!({"usd_per_hour": m.usd_per_hour})));
    }
    let cluster = text(job, "cluster");
    let launch = match text(job, "launch_type") {
        "" => "FARGATE",
        l => l,
    };
    let mut p = json!({"task_definition": definition, "count": count});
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
        return Ok(m.running(
            json!({"task_arns": arns, "cluster": cluster, "usd_per_hour": m.usd_per_hour}),
            POLL_S,
        ));
    }
    Ok(meter::booked(
        outputs(json!({"task_arns": arns, "status": "PROVISIONING", "cluster": cluster})),
        &m,
    ))
}

/// The task's meter. Its price: the node's own; else what the quote found (kept in the checkpoint); else Fargate's
/// for the CPU and memory in the overrides or the task definition, times the count. On EC2 it's the instances',
/// which ECS doesn't say: unknown (0) unless the node sets it.
fn ecs_meter(aws: &Aws, job: &Value, definition: &str, count: u64) -> Meter {
    let cluster = match text(job, "cluster") {
        "" => "default",
        c => c,
    };
    let fargate = text(job, "launch_type").is_empty() || text(job, "launch_type") == "FARGATE";
    let rate = || {
        let o = &job["params"]["overrides"];
        if let Some(p) = meter::fargate_price(&o["cpu"], &o["memory"]) {
            return Some(p);
        }
        let d = aws
            .call(
                "ecs",
                "DescribeTaskDefinition",
                &json!({"task_definition": definition}),
                json!({}),
            )
            .ok()?;
        let t = &d["task_definition"];
        meter::fargate_price(&t["cpu"], &t["memory"])
    };
    let usd_per_hour = match job["checkpoint"]["usd_per_hour"].as_f64() {
        Some(r) => r,
        None if fargate
            && job["params"]["usd_per_hour"]
                .as_f64()
                .is_none_or(|p| p <= 0.0) =>
        {
            rate().map_or(0.0, |r| r * count as f64)
        }
        None => meter::price(job, None),
    };
    Meter {
        key: "ecs".into(),
        service: format!("aws:ecs:{cluster}"),
        usd_per_hour,
        hours: meter::hours(job, 1.0),
        what: format!(
            "{count} ECS task{} of {definition} on {cluster}",
            if count == 1 { "" } else { "s" }
        ),
    }
}

fn ecs_check(
    aws: &Aws,
    cluster: &str,
    arns: &[Value],
    what: &str,
    m: &Meter,
) -> Result<Value, Fault> {
    let mut p = json!({"tasks": arns});
    if !cluster.is_empty() {
        p["cluster"] = json!(cluster);
    }
    let a = aws.call("ecs", "DescribeTasks", &p, json!({}))?;
    let tasks: Vec<Value> = a["tasks"].as_array().cloned().unwrap_or_default();
    if tasks.iter().any(|t| t["last_status"] != "STOPPED") || tasks.is_empty() {
        return Ok(m.running(
            json!({"task_arns": arns, "cluster": cluster, "usd_per_hour": m.usd_per_hour}),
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
