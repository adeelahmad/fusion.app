//! `machine` (group `compute/machine`, ADR-109): EC2 instances for a pool of rented machines, on the contract
//! `fusion_scale::cloud` reads (`params.action`: quote, check, launch, list, terminate).
//!
//! - **quote**: the price the owner set (`machine_usd_per_hour`); AWS's own price API isn't used, so the number is
//!   the owner's, never a guess. With spot, that price is also the most a spot instance may cost an hour.
//! - **launch**: `RunInstances` of one instance from the owner's image (`machine_image`), in their subnet and
//!   security group, tagged `fusion:pool=<pool>` and `Name=<name>`, running the user data Fusion wrote; it
//!   terminates when it shuts down (the user data's `shutdown -h` timer ends it after the pool's hours even if
//!   Fusion never asks). Nested virtualization is turned on (C8i, M8i, R8i…) so sandboxes' microVMs run there.
//!   With spot: a one-time spot instance that is terminated when AWS takes it back.
//! - **list**: `DescribeInstances` of the pool's tag; a spot instance AWS took back is `interrupted`.
//! - **terminate**: `TerminateInstances`; one already gone is not an error.

use fusion_compute_kit::aws::{Aws, Fault};
use fusion_compute_kit::job::{checked, step};
use serde_json::{Value, json};

use super::outputs;

/// The instance type when neither the pool nor the setting names one: nested virtualization, 4 vCPUs, 16 GB.
pub const DEFAULT_TYPE: &str = "m8i.xlarge";

/// The tag a pool's instances carry.
pub const TAG: &str = "fusion:pool";

fn setting<'a>(job: &'a Value, key: &str) -> &'a str {
    job["settings"][key].as_str().unwrap_or("").trim()
}

fn param<'a>(job: &'a Value, key: &str) -> &'a str {
    job["params"][key].as_str().unwrap_or("").trim()
}

fn spot(job: &Value) -> bool {
    job["params"]["spot"].as_bool().unwrap_or(false)
}

/// The instance type: the pool's, else the setting, else [`DEFAULT_TYPE`].
fn machine_type(job: &Value) -> &str {
    match param(job, "machine_type") {
        "" => match setting(job, "machine_type") {
            "" => DEFAULT_TYPE,
            t => t,
        },
        t => t,
    }
}

fn region(job: &Value) -> &str {
    match setting(job, "region") {
        "" => "us-east-1",
        r => r,
    }
}

/// The owner's price for one machine an hour.
fn price(job: &Value) -> Result<f64, Fault> {
    job["settings"]["machine_usd_per_hour"]
        .as_f64()
        .filter(|p| *p > 0.0)
        .ok_or_else(|| {
            Fault::setup(
                "EC2",
                format!(
                    "set the machines' price an hour (Settings › Plugins › AWS › Machine price; look up {} in {} on \
                     AWS's EC2 pricing page): Fusion checks it against your AI budgets before each start",
                    machine_type(job),
                    region(job)
                ),
            )
        })
}

pub fn answer(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    match param(job, "action") {
        "quote" => quote(job),
        "check" => Ok(check(aws, job)),
        "launch" => launch(aws, job),
        "list" => list(aws, job),
        "terminate" => terminate(aws, job),
        other => Err(Fault::setup(
            "EC2",
            format!(
                "the machine node has no action `{other}` (quote, check, launch, list, terminate)"
            ),
        )),
    }
}

fn quote(job: &Value) -> Result<Value, Fault> {
    let usd = price(job)?;
    Ok(outputs(json!({
        "usd_per_hour": usd,
        // the owner's number; with spot, the most it may cost
        "estimated": true,
        "what": format!("{}{} in {}", machine_type(job), if spot(job) { " (spot)" } else { "" }, region(job)),
    })))
}

/// Whether the settings work, spending nothing: the price, the image, and the keys (a DescribeInstances).
fn check(aws: &Aws, job: &Value) -> Value {
    let mut steps = vec![match price(job) {
        Ok(p) => step("Price", true, format!("${p:.3} an hour")),
        Err(f) => step("Price", false, f.words()),
    }];
    steps.push(match setting(job, "machine_image") {
        "" => step(
            "Image",
            false,
            "set the machines' image (an Ubuntu 24.04 AMI id in your region, ami-…)",
        ),
        i => step("Image", true, i),
    });
    steps.push(
        match aws.call(
            "ec2",
            "DescribeInstances",
            &json!({"filters": [{"name": "tag-key", "values": [TAG]}], "max_results": 5}),
            json!({}),
        ) {
            Ok(_) => step("Keys", true, format!("they can see instances in {}", region(job))),
            Err(f) => step(
                "Keys",
                false,
                format!(
                    "{} (the keys need ec2:RunInstances, ec2:DescribeInstances, ec2:TerminateInstances and \
                     ec2:CreateTags)",
                    f.words()
                ),
            ),
        },
    );
    if setting(job, "machine_security_group").is_empty() {
        steps.push(step(
            "Security group",
            false,
            "set one that lets in TCP 8790 and UDP 4242 (Fusion's link and its mesh), and nothing else",
        ));
    }
    checked(steps, json!({"machine_type": machine_type(job)}))
}

/// Base64 (the user data, as EC2's query API takes it).
pub fn base64(bytes: &[u8]) -> String {
    const A: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for c in bytes.chunks(3) {
        let n = (u32::from(c[0]) << 16)
            | (u32::from(*c.get(1).unwrap_or(&0)) << 8)
            | u32::from(*c.get(2).unwrap_or(&0));
        for (i, shift) in [18, 12, 6, 0].into_iter().enumerate() {
            if i <= c.len() {
                out.push(char::from(A[((n >> shift) & 63) as usize]));
            } else {
                out.push('=');
            }
        }
    }
    out
}

fn launch(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let what = "EC2 start";
    let image = match setting(job, "machine_image") {
        "" => {
            return Err(Fault::setup(
                what,
                "set the machines' image (Settings › Plugins › AWS: an Ubuntu 24.04 AMI id in your region)",
            ));
        }
        i => i,
    };
    let pool = param(job, "pool");
    let name = param(job, "name");
    if pool.is_empty() || name.is_empty() {
        return Err(Fault::setup(what, "the call names no pool or machine"));
    }
    let mut p = json!({
        "image_id": image,
        "instance_type": machine_type(job),
        "min_count": 1,
        "max_count": 1,
        "user_data": base64(job["params"]["user_data"].as_str().unwrap_or("").as_bytes()),
        "instance_initiated_shutdown_behavior": "terminate",
        "cpu_options": {"nested_virtualization": "enabled"},
        "tag_specifications": [{"resource_type": "instance", "tags": [
            {"key": TAG, "value": pool}, {"key": "Name", "value": name}]}],
        "metadata_options": {"http_tokens": "required"},
    });
    if let Some(sg) = Some(setting(job, "machine_security_group")).filter(|s| !s.is_empty()) {
        p["security_group_ids"] = json!([sg]);
    }
    if let Some(sn) = Some(setting(job, "machine_subnet")).filter(|s| !s.is_empty()) {
        p["subnet_id"] = json!(sn);
    }
    if spot(job) {
        let mut so = json!({"spot_instance_type": "one-time", "instance_interruption_behavior": "terminate"});
        if let Ok(usd) = price(job) {
            so["max_price"] = json!(format!("{usd:.4}"));
        }
        p["instance_market_options"] = json!({"market_type": "spot", "spot_options": so});
    }
    let r = aws.call("ec2", "RunInstances", &p, json!({}))?;
    let id = r["instances"][0]["instance_id"]
        .as_str()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| Fault::setup(what, "AWS started no instance"))?;
    Ok(outputs(json!({"id": id})))
}

/// An instance's state in the pools' words.
fn state(i: &Value) -> &'static str {
    let reason = i["state_reason"]["code"].as_str().unwrap_or("");
    match i["state"]["name"].as_str().unwrap_or("") {
        _ if reason.starts_with("Server.SpotInstance") => "interrupted",
        "pending" => "pending",
        "running" => "running",
        "stopping" | "stopped" | "shutting-down" => "stopping",
        _ => "gone",
    }
}

fn list(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let pool = param(job, "pool");
    let r = aws.call(
        "ec2",
        "DescribeInstances",
        &json!({"filters": [{"name": format!("tag:{TAG}"), "values": [pool]}]}),
        json!({}),
    )?;
    let machines: Vec<Value> = r["reservations"]
        .as_array()
        .into_iter()
        .flatten()
        .flat_map(|res| res["instances"].as_array().into_iter().flatten())
        .map(|i| {
            let name = i["tags"]
                .as_array()
                .and_then(|t| t.iter().find(|t| t["key"] == "Name"))
                .and_then(|t| t["value"].as_str())
                .unwrap_or("");
            json!({
                "id": i["instance_id"],
                "name": name,
                "state": state(i),
                "address": i["public_ip_address"].as_str().unwrap_or(""),
            })
        })
        .collect();
    Ok(outputs(json!({ "machines": machines })))
}

fn terminate(aws: &Aws, job: &Value) -> Result<Value, Fault> {
    let id = param(job, "id");
    if id.is_empty() {
        return Err(Fault::setup("EC2 stop", "the call names no instance"));
    }
    match aws.call(
        "ec2",
        "TerminateInstances",
        &json!({"instance_ids": [id]}),
        json!({}),
    ) {
        Ok(_) => Ok(outputs(json!({"ok": true}))),
        Err(f) if f.code == "InvalidInstanceID.NotFound" => Ok(outputs(json!({"ok": true}))),
        Err(f) => Err(f),
    }
}
