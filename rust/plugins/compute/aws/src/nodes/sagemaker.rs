//! `sagemaker_process`, `sagemaker_transform`: a SageMaker processing job (your container over S3 inputs) and a
//! batch transform (a SageMaker model over S3 data), started and (when asked) waited for. Both bill by the hour:
//! each quotes first and starts only when called again, is metered while waited for, and is stopped when the cost
//! layer says so (ADR-112).

use fusion_compute_kit::aws::{Aws, Fault};
use serde_json::{Value, json};

use super::meter::{self, Meter};
use super::{fill, need, outputs, pass, text, value};

/// How often a waited-for job is looked at, in seconds.
pub const POLL_S: u64 = 60;

/// A job name SageMaker takes (letters, digits and `-`, up to 63, unique in the account): the param's template
/// filled, else `fusion-{id}`, with the time in seconds after it so a re-run doesn't clash.
fn job_name(job: &Value, key: &str) -> String {
    let base = match text(job, key) {
        "" => fill("fusion-{id}", job),
        t => fill(t, job),
    };
    let mut name: String = base
        .chars()
        .map(|c| if c.is_ascii_alphanumeric() { c } else { '-' })
        .collect();
    if text(job, key).is_empty() || job["params"]["unique"] != false {
        name = format!("{name}-{}", fusion_compute_kit::job::now() as u64);
    }
    let name = name.trim_matches('-').to_string();
    let start = name.len().saturating_sub(63);
    name[start..].trim_start_matches('-').to_string()
}

/// The meter of `count` instances of `instance` for `hours`.
fn sagemaker_meter(
    job: &Value,
    key: &str,
    instance: &str,
    count: u64,
    hours: f64,
    what: &str,
) -> Meter {
    Meter {
        key: key.into(),
        service: format!("aws:sagemaker:{instance}"),
        usd_per_hour: meter::price(
            job,
            meter::sagemaker_price(instance).map(|p| p * count as f64),
        ),
        hours,
        what: format!(
            "{what} on {count} × {instance}{}",
            if meter::sagemaker_price(instance).is_none() && meter::price(job, None) == 0.0 {
                " (price unknown: set Price per hour)"
            } else {
                ""
            }
        ),
    }
}

/// The name the quote picked, so the job started on the next call is the one quoted.
fn quoted_name(job: &Value, key: &str) -> String {
    match job["checkpoint"]["name"].as_str() {
        Some(n) if !n.is_empty() => n.to_string(),
        _ => job_name(job, key),
    }
}

/// The execution role: the param, else the plugin's setting (the one training uses).
fn role<'a>(job: &'a Value, what: &str) -> Result<&'a str, Fault> {
    match text(job, "role_arn") {
        "" => match job["settings"]["role_arn"].as_str().map(str::trim) {
            Some(r) if !r.is_empty() => Ok(r),
            _ => Err(Fault::setup(
                what,
                "no execution role: set `role_arn` on the node, or the SageMaker role in Settings › Plugins › AWS",
            )),
        },
        r => Ok(r),
    }
}

/// `[{"name", "s3_uri", "local_path"}]` (or AWS's own form, kept) as processing inputs.
fn processing_inputs(list: &Value) -> Value {
    Value::Array(
        list.as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, x)| {
                if x.get("s3_input").is_some()
                    || x.get("S3Input").is_some()
                    || x.get("dataset_definition").is_some()
                {
                    return x.clone();
                }
                let name = x["name"]
                    .as_str()
                    .map_or_else(|| format!("input-{}", i + 1), str::to_string);
                let local = x["local_path"].as_str().map_or_else(
                    || format!("/opt/ml/processing/input/{name}"),
                    str::to_string,
                );
                json!({"input_name": name, "s3_input": {
                    "s3_uri": x["s3_uri"], "local_path": local,
                    "s3_data_type": x["s3_data_type"].as_str().unwrap_or("S3Prefix"),
                    "s3_input_mode": "File",
                }})
            })
            .collect(),
    )
}

/// `[{"name", "s3_uri", "local_path"}]` (or AWS's own form, kept) as processing outputs.
fn processing_outputs(list: &Value) -> Value {
    Value::Array(
        list.as_array()
            .into_iter()
            .flatten()
            .enumerate()
            .map(|(i, x)| {
                if x.get("s3_output").is_some() || x.get("S3Output").is_some() {
                    return x.clone();
                }
                let name = x["name"]
                    .as_str()
                    .map_or_else(|| format!("output-{}", i + 1), str::to_string);
                let local = x["local_path"].as_str().map_or_else(
                    || format!("/opt/ml/processing/output/{name}"),
                    str::to_string,
                );
                json!({"output_name": name, "s3_output": {
                    "s3_uri": x["s3_uri"], "local_path": local, "s3_upload_mode": "EndOfJob",
                }})
            })
            .collect(),
    )
}

pub fn process(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "SageMaker processing";
    let instance = match text(job, "instance_type") {
        "" => "ml.m5.xlarge",
        t => t,
    };
    let count = job["params"]["instance_count"].as_u64().unwrap_or(1).max(1);
    let max_s = job["params"]["max_runtime_in_seconds"]
        .as_u64()
        .unwrap_or(3600)
        .clamp(1, 432_000);
    let m = sagemaker_meter(
        job,
        "processing",
        instance,
        count,
        meter::hours(job, max_s as f64 / 3600.0),
        "SageMaker processing",
    );
    if let Some(name) = job["checkpoint"]["processing_job_name"].as_str() {
        if let Some(why) = meter::stop_asked(job) {
            aws.call(
                "sagemaker",
                "StopProcessingJob",
                &json!({"processing_job_name": name}),
                json!({}),
            )?;
            return Err(meter::stopped(what, &format!("the job {name}"), why));
        }
        return process_check(aws, name, what, &m);
    }
    let image = need(job, "image_uri", what)?;
    let role = role(job, what)?;
    let name = quoted_name(job, "processing_job_name");
    if meter::first(job) {
        return Ok(m.quote(json!({"name": name})));
    }
    let mut app = json!({"image_uri": image});
    pass(
        job,
        &["container_entrypoint", "container_arguments"],
        &mut app,
    );
    let mut p = json!({
        "processing_job_name": name,
        "role_arn": role,
        "app_specification": app,
        "processing_resources": {"cluster_config": {
            "instance_type": instance,
            "instance_count": count,
            "volume_size_in_gb": job["params"]["volume_size_in_gb"].as_u64().unwrap_or(30).max(1),
        }},
        "stopping_condition": {
            "max_runtime_in_seconds": max_s,
        },
    });
    if let Some(i) = value(job, "inputs").filter(Value::is_array) {
        p["processing_inputs"] = processing_inputs(&i);
    }
    if let Some(o) = value(job, "outputs").filter(Value::is_array) {
        p["processing_output_config"] = json!({"outputs": processing_outputs(&o)});
    }
    pass(job, &["environment", "network_config", "tags"], &mut p);
    let a = aws.call("sagemaker", "CreateProcessingJob", &p, json!({}))?;
    if job["params"]["wait"] == true {
        return Ok(m.running(json!({"processing_job_name": name}), POLL_S));
    }
    Ok(meter::booked(
        outputs(json!({
            "job_name": name, "job_arn": a["processing_job_arn"], "status": "InProgress",
        })),
        &m,
    ))
}

fn process_check(aws: &Aws, name: &str, what: &str, m: &Meter) -> Result<Value, Fault> {
    let d = aws.call(
        "sagemaker",
        "DescribeProcessingJob",
        &json!({"processing_job_name": name}),
        json!({}),
    )?;
    let status = d["processing_job_status"].as_str().unwrap_or("");
    match status {
        "Completed" => {
            let uris: Vec<Value> = d["processing_output_config"]["outputs"]
                .as_array()
                .into_iter()
                .flatten()
                .map(|o| json!({"name": o["output_name"], "s3_uri": o["s3_output"]["s3_uri"]}))
                .collect();
            Ok(outputs(json!({
                "job_name": name, "job_arn": d["processing_job_arn"], "status": status, "outputs": uris,
                "started": d["processing_start_time"], "ended": d["processing_end_time"],
            })))
        }
        "Failed" | "Stopped" => Err(ended(what, name, status, &d)),
        _ => Ok(m.running(json!({"processing_job_name": name}), POLL_S)),
    }
}

/// A job that failed or was stopped, as the node's error.
fn ended(what: &str, name: &str, status: &str, d: &Value) -> Fault {
    let mut f = Fault::setup(
        what,
        format!(
            "the job {name} {}: {}",
            status.to_ascii_lowercase(),
            d["failure_reason"].as_str().unwrap_or("no reason given")
        ),
    );
    f.hint = format!("its logs are in CloudWatch, /aws/sagemaker/*Jobs, stream {name}/...");
    f
}

pub fn transform(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "SageMaker batch transform";
    let instance = match text(job, "instance_type") {
        "" => "ml.m5.large",
        t => t,
    };
    let count = job["params"]["instance_count"].as_u64().unwrap_or(1).max(1);
    let m = sagemaker_meter(
        job,
        "transform",
        instance,
        count,
        meter::hours(job, 1.0),
        "SageMaker batch transform",
    );
    if let Some(name) = job["checkpoint"]["transform_job_name"].as_str() {
        if let Some(why) = meter::stop_asked(job) {
            aws.call(
                "sagemaker",
                "StopTransformJob",
                &json!({"transform_job_name": name}),
                json!({}),
            )?;
            return Err(meter::stopped(what, &format!("the job {name}"), why));
        }
        return transform_check(aws, name, what, &m);
    }
    let model = need(job, "model_name", what)?;
    let input = need(job, "s3_uri", what)?;
    let output = need(job, "s3_output_path", what)?;
    let name = quoted_name(job, "transform_job_name");
    if meter::first(job) {
        return Ok(m.quote(json!({"name": name})));
    }
    let mut source = json!({"s3_uri": input, "s3_data_type": "S3Prefix"});
    pass(job, &["s3_data_type"], &mut source);
    let mut t_in = json!({"data_source": {"s3_data_source": source}});
    pass(
        job,
        &["content_type", "split_type", "compression_type"],
        &mut t_in,
    );
    let mut t_out = json!({"s3_output_path": output});
    pass(job, &["accept", "assemble_with", "kms_key_id"], &mut t_out);
    let mut p = json!({
        "transform_job_name": name,
        "model_name": model,
        "transform_input": t_in,
        "transform_output": t_out,
        "transform_resources": {
            "instance_type": instance,
            "instance_count": count,
        },
    });
    pass(
        job,
        &[
            "max_payload_in_mb",
            "max_concurrent_transforms",
            "batch_strategy",
            "environment",
            "data_processing",
            "tags",
        ],
        &mut p,
    );
    let a = aws.call("sagemaker", "CreateTransformJob", &p, json!({}))?;
    if job["params"]["wait"] == true {
        return Ok(m.running(json!({"transform_job_name": name}), POLL_S));
    }
    Ok(meter::booked(
        outputs(json!({
            "job_name": name, "job_arn": a["transform_job_arn"], "status": "InProgress",
            "s3_output_path": output,
        })),
        &m,
    ))
}

fn transform_check(aws: &Aws, name: &str, what: &str, m: &Meter) -> Result<Value, Fault> {
    let d = aws.call(
        "sagemaker",
        "DescribeTransformJob",
        &json!({"transform_job_name": name}),
        json!({}),
    )?;
    let status = d["transform_job_status"].as_str().unwrap_or("");
    match status {
        "Completed" => Ok(outputs(json!({
            "job_name": name, "job_arn": d["transform_job_arn"], "status": status,
            "s3_output_path": d["transform_output"]["s3_output_path"],
            "started": d["transform_start_time"], "ended": d["transform_end_time"],
        }))),
        "Failed" | "Stopped" => Err(ended(what, name, status, &d)),
        _ => Ok(m.running(json!({"transform_job_name": name}), POLL_S)),
    }
}
