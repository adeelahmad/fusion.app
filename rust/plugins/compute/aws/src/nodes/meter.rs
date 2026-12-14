//! Jobs that bill by the hour (Batch, ECS, SageMaker processing and transform) under Fusion's cost layer
//! (ADR-112, docs/user/costs.md "Plugin jobs that bill by the hour"): quote first and start only when called again,
//! say `running` on every poll, and stop the job when the checkpoint carries `fusion_stop`.

use fusion_compute_kit::job::pending;
use serde_json::{Value, json};

/// SageMaker processing and batch transform on-demand prices, USD per hour, in us-east-1 (list prices as known on
/// 2026-12-14; other regions cost somewhat more). Only an estimate: set the node's "Price per hour" to your own.
pub const SAGEMAKER_CPU: [(&str, f64); 8] = [
    ("ml.t3.medium", 0.05),
    ("ml.m5.large", 0.115),
    ("ml.m5.xlarge", 0.23),
    ("ml.m5.2xlarge", 0.461),
    ("ml.m5.4xlarge", 0.922),
    ("ml.c5.xlarge", 0.204),
    ("ml.c5.2xlarge", 0.408),
    ("ml.c5.4xlarge", 0.816),
];

/// Fargate (Linux, x86) in us-east-1: USD per vCPU-hour and per GB-hour.
pub const FARGATE: (f64, f64) = (0.040_48, 0.004_445);

/// One job's meter: what the cost layer is told.
pub struct Meter {
    pub key: String,
    pub service: String,
    pub usd_per_hour: f64,
    pub hours: f64,
    pub what: String,
}

impl Meter {
    pub fn json(&self, running: bool) -> Value {
        json!({
            "key": self.key, "service": self.service, "usd_per_hour": self.usd_per_hour,
            "hours": self.hours, "what": self.what, "running": running,
        })
    }

    /// The first reply: nothing started yet, the cost asked about. The node starts the job when called again
    /// with `checkpoint` (which carries `quoted` and whatever the start needs, such as the job's name).
    pub fn quote(&self, mut checkpoint: Value) -> Value {
        checkpoint["quoted"] = json!(true);
        let mut r = pending(checkpoint, 1);
        r["meter"] = self.json(false);
        r
    }

    /// A poll's reply while the job runs.
    pub fn running(&self, checkpoint: Value, after_s: u64) -> Value {
        let mut r = pending(checkpoint, after_s);
        r["meter"] = self.json(true);
        r
    }
}

/// The node's own price per hour (`usd_per_hour`), else `fallback` (a list price, or 0 when none is known).
pub fn price(job: &Value, fallback: Option<f64>) -> f64 {
    job["params"]["usd_per_hour"]
        .as_f64()
        .filter(|p| *p > 0.0)
        .or(fallback)
        .unwrap_or(0.0)
}

/// A SageMaker CPU instance's list price.
pub fn sagemaker_price(instance: &str) -> Option<f64> {
    SAGEMAKER_CPU
        .iter()
        .chain(crate::node::PRICES.iter())
        .find(|(n, _)| *n == instance)
        .map(|(_, p)| *p)
}

/// A Fargate task's price from its CPU units (1024 = 1 vCPU) and memory in MB, as a task definition or its
/// overrides give them (numbers or text).
pub fn fargate_price(cpu: &Value, memory: &Value) -> Option<f64> {
    let num = |v: &Value| v.as_f64().or_else(|| v.as_str()?.trim().parse().ok());
    let (c, m) = (num(cpu)?, num(memory)?);
    Some(c / 1024.0 * FARGATE.0 + m / 1024.0 * FARGATE.1)
}

/// How long the job is expected to run, in hours: the node's `hours`, else `default` (at least a minute).
pub fn hours(job: &Value, default: f64) -> f64 {
    job["params"]["hours"]
        .as_f64()
        .filter(|h| *h > 0.0)
        .unwrap_or(default)
        .max(1.0 / 60.0)
}

/// A job's reply when it was started and not waited for: Fusion can't see it end, so it is booked at its quote.
pub fn booked(mut reply: Value, m: &Meter) -> Value {
    let usd = m.usd_per_hour * m.hours;
    if usd > 0.0 {
        reply["cost"] = json!((usd * 1e6).round() / 1e6);
    }
    reply
}

/// The node's error once it stopped the job because the cost layer asked.
pub fn stopped(what: &str, done: &str, why: &str) -> fusion_compute_kit::aws::Fault {
    let mut f =
        fusion_compute_kit::aws::Fault::setup(what, format!("Fusion stopped {done}: {why}"));
    f.hint = "raise the budget or the OK's cap in Settings › Costs, then run it again".into();
    f
}

/// Why the cost layer asked the job to stop, when it did.
pub fn stop_asked(job: &Value) -> Option<&str> {
    job["checkpoint"]["fusion_stop"]
        .as_str()
        .filter(|s| !s.is_empty())
}

/// Whether this call is the first (nothing quoted yet).
pub fn first(job: &Value) -> bool {
    job["checkpoint"]["quoted"] != true
}
