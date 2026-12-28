//! What the node does with a job (see main.rs).

use fusion_compute_kit::job::{self, chosen, fail, max_seconds, need, pending, setting, step};
use fusion_compute_kit::net::{self, status, why};
use fusion_compute_kit::sigv4::{self, Keys, UNSIGNED, sha256_hex};
use fusion_compute_kit::upload;
use serde_json::{Value, json};

/// SageMaker training's on-demand price, USD per hour, in us-east-1 (AWS's list prices as known on 2026-12-05;
/// other regions cost somewhat more). Only an estimate: set the plugin's "Price per hour" to your own.
pub const PRICES: [(&str, f64); 12] = [
    ("ml.g4dn.xlarge", 0.736),
    ("ml.g4dn.2xlarge", 1.053),
    ("ml.g5.xlarge", 1.408),
    ("ml.g5.2xlarge", 1.515),
    ("ml.g5.4xlarge", 2.03),
    ("ml.g5.8xlarge", 3.06),
    ("ml.g5.12xlarge", 7.09),
    ("ml.g6.xlarge", 1.1736),
    ("ml.g6.2xlarge", 1.3854),
    ("ml.p3.2xlarge", 3.825),
    ("ml.p4d.24xlarge", 37.688),
    ("ml.p5.48xlarge", 113.07),
];
const INPUT: &str = "/opt/ml/input/data/job/job.tar";

struct Ctx<'a> {
    keys: Keys,
    region: &'a str,
    bucket: &'a str,
    s3: String,
    sagemaker: String,
    prefix: String,
}

impl Ctx<'_> {
    fn object_url(&self, key: &str) -> String {
        format!("{}/{}", self.s3, sigv4::encode(key, true))
    }

    fn s3_call(&self, method: &str, key: &str, query: &str, extra: Value) -> Value {
        let mut url = self.object_url(key);
        if !query.is_empty() {
            url = format!("{url}?{query}");
        }
        let headers = sigv4::sign(
            &self.keys,
            &sigv4::Request {
                method,
                url: &url,
                region: self.region,
                service: "s3",
                headers: vec![],
                payload: UNSIGNED.into(),
                time: job::now() as u64,
            },
        );
        let mut req =
            json!({"method": method, "url": url, "headers": sigv4::headers_json(&headers)});
        if let (Some(r), Some(e)) = (req.as_object_mut(), extra.as_object()) {
            r.extend(e.clone());
        }
        net::call(&req)
    }

    /// One SageMaker API call (its JSON protocol).
    fn sm(&self, op: &str, body: Value) -> Value {
        let text = body.to_string();
        let url = format!("{}/", self.sagemaker);
        let headers = sigv4::sign(
            &self.keys,
            &sigv4::Request {
                method: "POST",
                url: &url,
                region: self.region,
                service: "sagemaker",
                headers: vec![
                    ("content-type".into(), "application/x-amz-json-1.1".into()),
                    ("x-amz-target".into(), format!("SageMaker.{op}")),
                ],
                payload: sha256_hex(text.as_bytes()),
                time: job::now() as u64,
            },
        );
        net::call(
            &json!({"method": "POST", "url": url, "headers": sigv4::headers_json(&headers), "body": text}),
        )
    }

    /// The job's files deleted from the bucket (best effort: what's left, in words).
    fn clean(&self, keys: &[String]) -> Vec<String> {
        keys.iter()
            .filter_map(|k| {
                let r = self.s3_call("DELETE", k, "", json!({}));
                (!matches!(status(&r), 200..=299 | 404)).then(|| {
                    format!(
                        "{} (delete s3://{}/{k} yourself: it holds your clips)",
                        why("deleting", &r),
                        self.bucket
                    )
                })
            })
            .collect()
    }
}

fn ctx(job: &Value) -> Result<Ctx<'_>, String> {
    let region = need(job, "region", "The AWS region")?;
    let bucket = need(job, "bucket", "The S3 bucket")?;
    let run = job["params"]["name"].as_str().unwrap_or("job");
    Ok(Ctx {
        keys: Keys {
            access: need(job, "access_key_id", "The AWS access key id")?.to_string(),
            secret: need(job, "secret_access_key", "The AWS secret access key")?.to_string(),
            token: setting(job, "session_token").to_string(),
        },
        region,
        bucket,
        s3: match setting(job, "s3_endpoint") {
            "" => format!("https://{bucket}.s3.{region}.amazonaws.com"),
            e => format!("{}/{bucket}", e.trim_end_matches('/')),
        },
        sagemaker: match setting(job, "sagemaker_endpoint") {
            "" => format!("https://api.sagemaker.{region}.amazonaws.com"),
            e => e.trim_end_matches('/').to_string(),
        },
        prefix: format!("fusion/{}", job::slug(run, 40)),
    })
}

pub fn answer(job: &Value) -> Value {
    let c = match ctx(job) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let ck = job["checkpoint"].clone();
    match job["params"]["action"].as_str().unwrap_or("start") {
        "quote" => quote(job),
        "check" => check(job, &c),
        "start" if ck.is_null() => start(job, &c),
        "start" | "poll" => poll(&c, ck),
        "stop" => stop(&c, &ck),
        other => fail(format!("unknown action `{other}`")),
    }
}

fn instance(job: &Value) -> &str {
    match chosen(job, "instance_type") {
        "" => "ml.g5.xlarge",
        t => t,
    }
}

/// The instance's hourly price: the owner's own ("Price per hour"), else the list price above (estimated), and
/// whether it's an estimate.
fn price(job: &Value) -> Option<(f64, bool)> {
    // the owner's price is for the instance the settings name, not another one a trial asks for
    if let Some(p) = job["settings"]["usd_per_hour"]
        .as_f64()
        .filter(|p| *p > 0.0 && instance(job) == setting(job, "instance_type"))
    {
        return Some((p, false));
    }
    let t = instance(job);
    PRICES
        .iter()
        .find(|(n, _)| *n == t)
        .map(|(_, p)| (*p, true))
}

/// What a run costs an hour, before it starts.
fn quote(job: &Value) -> Value {
    let spot = job["settings"]["spot"].as_bool().unwrap_or(false);
    match price(job) {
        Some((p, estimated)) => json!({"outputs": {
            "usd_per_hour": p,
            "max_hours": max_seconds(job) as f64 / 3600.0,
            "estimated": estimated,
            "what": format!("1 × {}{} in {}", instance(job), if spot { " (spot: usually less)" } else { "" },
                            setting(job, "region")),
        }}),
        None => fail(format!(
            "Fusion doesn't know what an {} costs: set \"Price per hour\" in the plugin's settings (Settings › Plugins)",
            instance(job)
        )),
    }
}

/// One call of an AWS query API (STS, IAM): form in, XML out.
fn query(c: &Ctx<'_>, host: &str, region: &str, service: &str, form: &str) -> Value {
    let url = format!("https://{host}/");
    let headers = sigv4::sign(
        &c.keys,
        &sigv4::Request {
            method: "POST",
            url: &url,
            region,
            service,
            headers: vec![(
                "content-type".into(),
                "application/x-www-form-urlencoded; charset=utf-8".into(),
            )],
            payload: sha256_hex(form.as_bytes()),
            time: job::now() as u64,
        },
    );
    net::call(
        &json!({"method": "POST", "url": url, "headers": sigv4::headers_json(&headers), "body": form}),
    )
}

/// The text of the first `<tag>` in an XML reply.
fn xml<'a>(body: &'a str, tag: &str) -> Option<&'a str> {
    let open = format!("<{tag}>");
    let from = body.find(&open)? + open.len();
    let to = body[from..].find(&format!("</{tag}>"))? + from;
    Some(&body[from..to])
}

/// Whether the settings work, spending nothing: the keys (STS), the bucket (a small file written, read back and
/// deleted), SageMaker (its job list read), the role (IAM, when the keys may read it) and the price. No training
/// job is started.
fn check(job: &Value, c: &Ctx<'_>) -> Value {
    let mut steps = Vec::new();
    let sts = query(
        c,
        &format!("sts.{}.amazonaws.com", c.region),
        c.region,
        "sts",
        "Action=GetCallerIdentity&Version=2011-06-15",
    );
    let body = sts["body"].as_str().unwrap_or("");
    if status(&sts) != 200 {
        steps.push(step(
            "Access key",
            false,
            format!(
                "{} (check the access key and secret, and the region)",
                why("asking AWS who the key is", &sts)
            ),
        ));
        return job::checked(steps, json!({}));
    }
    steps.push(step(
        "Access key",
        true,
        format!(
            "the key is {} in account {}",
            xml(body, "Arn").unwrap_or("?"),
            xml(body, "Account").unwrap_or("?")
        ),
    ));
    let key = format!("{}/check.txt", c.prefix);
    let text = "Fusion's check of the bucket. Safe to delete.";
    let put = c.s3_call(
        "PUT",
        &key,
        "",
        json!({"body": text, "headers": {"content-type": "text/plain"}}),
    );
    let got = c.s3_call("GET", &key, "", json!({}));
    let _ = c.s3_call("DELETE", &key, "", json!({}));
    steps.push(step(
        "S3 bucket",
        status(&put) / 100 == 2 && got["body"].as_str() == Some(text),
        if status(&put) / 100 != 2 {
            format!(
                "{} (is s3://{} in {}, and may the key write to it?)",
                why("writing a file", &put),
                c.bucket,
                c.region
            )
        } else if status(&got) / 100 != 2 {
            why("reading it back", &got)
        } else {
            format!("wrote, read back and deleted s3://{}/{key}", c.bucket)
        },
    ));
    let sm = c.sm("ListTrainingJobs", json!({"MaxResults": 1}));
    steps.push(step(
        "SageMaker",
        status(&sm) / 100 == 2,
        if status(&sm) / 100 == 2 {
            format!("the key may use SageMaker in {}", c.region)
        } else {
            format!(
                "{} (the key needs SageMaker's training permissions)",
                why("listing training jobs", &sm)
            )
        },
    ));
    let role = setting(job, "role_arn");
    let name = role.rsplit('/').next().unwrap_or("");
    if !role.starts_with("arn:aws") || !role.contains(":role/") || name.is_empty() {
        steps.push(step(
            "Execution role",
            false,
            "set the SageMaker execution role's ARN (arn:aws:iam::<account>:role/<name>) in Settings › Plugins",
        ));
    } else {
        let iam = query(
            c,
            "iam.amazonaws.com",
            "us-east-1",
            "iam",
            &format!(
                "Action=GetRole&RoleName={}&Version=2010-05-08",
                sigv4::encode(name, false)
            ),
        );
        let b = iam["body"].as_str().unwrap_or("");
        steps.push(match status(&iam) {
            200 if b.contains("sagemaker.amazonaws.com") => {
                step("Execution role", true, format!("{name} exists and SageMaker may use it"))
            }
            200 => step(
                "Execution role",
                false,
                format!("{name} exists, but SageMaker isn't allowed to use it: add sagemaker.amazonaws.com to its trust policy"),
            ),
            404 => step("Execution role", false, format!("there's no role {name} in this account")),
            _ => step(
                "Execution role",
                true,
                format!("not checked: the key may not read IAM ({}); a wrong role shows when a run starts", status(&iam)),
            ),
        });
    }
    let price = price(job);
    steps.push(step(
        "Price",
        price.is_some(),
        match price {
            Some((p, true)) => format!("about ${p:.3} an hour for an {} (us-east-1 list price)", instance(job)),
            Some((p, false)) => format!("${p:.3} an hour for an {} (your price)", instance(job)),
            None => format!(
                "Fusion doesn't know what an {} costs: set \"Price per hour\" in the plugin's settings",
                instance(job)
            ),
        },
    ));
    job::checked(steps, json!({"instance_type": instance(job)}))
}

/// How far the trainer is, copied to S3 by SageMaker while it trains.
fn live_key(c: &Ctx<'_>) -> String {
    format!("{}/live/progress.jsonl", c.prefix)
}

fn input_key(c: &Ctx<'_>) -> String {
    format!("{}/input/job.tar", c.prefix)
}

fn start(job: &Value, c: &Ctx<'_>) -> Value {
    let role = match need(job, "role_arn", "The SageMaker execution role") {
        Ok(r) => r,
        Err(e) => return fail(e),
    };
    let bundle = job["params"]["bundle"].as_str().unwrap_or("job.tar");
    let command = job["params"]["command"].as_str().unwrap_or("sh remote.sh");
    let work = job["work"].as_str().unwrap_or("/work");
    let size = match job::size(work, bundle) {
        Ok(s) => s,
        Err(e) => return fail(format!("the job to upload: {e}")),
    };
    let key = input_key(c);
    let put = |method: &str, query: &str, extra: Value| c.s3_call(method, &key, query, extra);
    if let Err(e) = upload::put(
        &put,
        &format!("/work/{bundle}"),
        size,
        upload::SINGLE_MAX,
        upload::PART,
    ) {
        return fail(format!("{e} (to s3://{})", c.bucket));
    }
    let max = max_seconds(job);
    let name = format!(
        "fusion-{}-{}",
        job::slug(job["params"]["name"].as_str().unwrap_or("job"), 40),
        job::now() as u64
    );
    let spot = job["settings"]["spot"].as_bool().unwrap_or(false);
    let mut stopping = json!({"MaxRuntimeInSeconds": max});
    if spot {
        stopping["MaxWaitTimeInSeconds"] = json!(max * 2);
    }
    let script = format!("set -u; mkdir -p /w && tar -xf {INPUT} -C /w && cd /w && {command}");
    let image = setting(job, "image").replace("{region}", c.region);
    let r = c.sm(
        "CreateTrainingJob",
        json!({
            "TrainingJobName": name,
            "AlgorithmSpecification": {
                "TrainingImage": image,
                "TrainingInputMode": "File",
                "ContainerEntrypoint": ["bash", "-c"],
                "ContainerArguments": [script],
            },
            "RoleArn": role,
            "InputDataConfig": [{
                "ChannelName": "job",
                "DataSource": {"S3DataSource": {
                    "S3DataType": "S3Prefix",
                    "S3Uri": format!("s3://{}/{}/input/", c.bucket, c.prefix),
                    "S3DataDistributionType": "FullyReplicated",
                }},
            }],
            "OutputDataConfig": {"S3OutputPath": format!("s3://{}/{}/output/", c.bucket, c.prefix)},
            "ResourceConfig": {
                "InstanceType": instance(job),
                "InstanceCount": 1,
                "VolumeSizeInGB": (size * 3 / 1_000_000_000 + 30).max(30),
            },
            // (what's written there goes to S3 while it trains: how far it is)
            "CheckpointConfig": {"S3Uri": format!("s3://{}/{}/live/", c.bucket, c.prefix),
                                 "LocalPath": "/opt/ml/checkpoints"},
            "StoppingCondition": stopping,
            "EnableManagedSpotTraining": spot,
            "Environment": {"FUSION_RESULT": "/opt/ml/model/out.tar",
                            "FUSION_PROGRESS": "/opt/ml/checkpoints/progress.jsonl", "FUSION_MAX_SECONDS": max.to_string()},
        }),
    );
    if status(&r) / 100 != 2 {
        let left = c.clean(&[key]);
        let mut m = why("starting the SageMaker training job", &r);
        if r["body"]
            .as_str()
            .unwrap_or("")
            .contains("ResourceLimitExceeded")
        {
            m = format!(
                "{m}. Your AWS account may use no {} for training jobs yet: in the AWS console, Service Quotas › \
                 Amazon SageMaker, ask for \"{} for training job usage\" (and \"for spot training job usage\" with \
                 spot) of at least 1, or pick another instance type",
                instance(job),
                instance(job)
            );
        }
        if !left.is_empty() {
            m = format!("{m}; {}", left.join("; "));
        }
        return fail(m);
    }
    // billed by SageMaker's billable seconds at the end; till then counted from the start at this rate
    let rate = price(job).map_or(0.0, |(p, _)| p);
    pending(
        json!({"job": name, "started": job::now(), "usd_per_hour": rate,
               "message": format!("SageMaker job {name} starting on an {}", instance(job))}),
        60,
    )
}

fn poll(c: &Ctx<'_>, mut ck: Value) -> Value {
    let Some(name) = ck["job"].as_str().map(str::to_string) else {
        return fail("the checkpoint names no training job: start again");
    };
    let r = c.sm("DescribeTrainingJob", json!({"TrainingJobName": name}));
    if status(&r) / 100 != 2 {
        ck["message"] = json!(why("asking SageMaker", &r));
        return pending(ck, 120);
    }
    let d = net::body_json(&r);
    let input = input_key(c);
    let live = live_key(c);
    // what SageMaker bills: its billable seconds (fewer with spot) at the instance's rate
    let billable = d["BillableTimeInSeconds"].as_f64().unwrap_or(0.0);
    let rate = ck["usd_per_hour"].as_f64().unwrap_or(0.0);
    let billed =
        json!({"billable_s": billable, "usd_per_hour": rate, "usd": billable / 3600.0 * rate});
    match d["TrainingJobStatus"].as_str().unwrap_or("") {
        "Completed" => {
            let uri = d["ModelArtifacts"]["S3ModelArtifacts"]
                .as_str()
                .unwrap_or("");
            let Some(key) = uri
                .strip_prefix(&format!("s3://{}/", c.bucket))
                .map(str::to_string)
            else {
                return fail(format!("SageMaker kept the result somewhere else ({uri})"));
            };
            let got = c.s3_call("GET", &key, "", json!({"save_to": "/work/result.tar.gz"}));
            if status(&got) / 100 != 2 || got.get("saved").is_none() {
                return fail(why("downloading the result", &got));
            }
            let left = c.clean(&[input, key, live]);
            let mut facts = billed;
            facts["bytes"] = got["saved"].clone();
            if !left.is_empty() {
                facts["warning"] = json!(left.join("; "));
            }
            job::done("result.tar.gz", facts)
        }
        "Failed" => {
            let _ = c.clean(&[input, live]);
            job::fail_with(
                format!(
                    "the SageMaker job failed: {}",
                    d["FailureReason"].as_str().unwrap_or("no reason given")
                ),
                billed,
            )
        }
        "Stopped" => {
            let _ = c.clean(&[input, live]);
            job::fail_with("the SageMaker job was stopped", billed)
        }
        _ => {
            let secondary = d["SecondaryStatus"].as_str().unwrap_or("InProgress");
            if secondary == "Training" {
                let p = c.s3_call("GET", &live, "", json!({}));
                job::keep_progress(&mut ck, p["body"].as_str().filter(|_| status(&p) == 200));
            }
            let detail = d["SecondaryStatusTransitions"]
                .as_array()
                .and_then(|t| t.last())
                .and_then(|t| t["StatusMessage"].as_str())
                .unwrap_or("");
            ck["message"] = json!(format!(
                "SageMaker: {secondary}{}",
                if detail.is_empty() {
                    String::new()
                } else {
                    format!(": {detail}")
                }
            ));
            pending(ck, 60)
        }
    }
}

fn stop(c: &Ctx<'_>, ck: &Value) -> Value {
    let mut left = Vec::new();
    if let Some(name) = ck["job"].as_str() {
        let r = c.sm("StopTrainingJob", json!({"TrainingJobName": name}));
        // a job that already ended can't be stopped: that's fine
        if status(&r) / 100 != 2
            && !why("", &r).contains("ValidationException")
            && status(&r) != 400
        {
            left.push(format!(
                "{} (stop {name} in the SageMaker console)",
                why("stopping the training job", &r)
            ));
        }
    }
    left.extend(c.clean(&[input_key(c), live_key(c)]));
    if left.is_empty() {
        job::stopped()
    } else {
        fail(left.join("; "))
    }
}

#[cfg(test)]
mod tests;
