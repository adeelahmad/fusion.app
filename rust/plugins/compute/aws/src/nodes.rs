//! The `aws` plugin's service nodes (ADR-106, ADR-109, ADR-111): `plugin.aws.<service>_<action>`, each a param check and
//! one or two calls of the shared AWS layer (`fusion_compute_kit::aws`, ADR-108). The job's `kind` says which.

mod dynamodb;
mod jobs;
mod lambda;
pub mod machine;
mod messaging;
mod meter;
mod s3;
mod sagemaker;
mod sfn;

use fusion_compute_kit::aws::{Aws, Fault};
use serde_json::{Value, json};

/// The node ids this module answers (the rest of `plugin.aws.*` is `train`, in node.rs).
pub const IDS: [&str; 22] = [
    "s3_get",
    "s3_import",
    "s3_put",
    "s3_list",
    "s3_delete",
    "s3_presign",
    "lambda_invoke",
    "sqs_send",
    "sqs_receive",
    "sqs_delete",
    "sns_publish",
    "events_put",
    "sfn_start",
    "sfn_describe",
    "dynamodb_get",
    "dynamodb_put",
    "dynamodb_query",
    "batch_submit",
    "ecs_run_task",
    "sagemaker_process",
    "sagemaker_transform",
    "machine",
];

/// The node's id from the job's kind (`plugin.aws.s3_get` → `s3_get`).
pub fn id(job: &Value) -> &str {
    let kind = job["kind"].as_str().unwrap_or("");
    kind.strip_prefix("plugin.aws.").unwrap_or(kind)
}

/// The reply for one of [`IDS`].
pub fn answer(job: &Value) -> Value {
    let id = id(job);
    let aws = match Aws::from_job(job) {
        Ok(a) => a,
        Err(f) => return f.reply(),
    };
    let r = match id {
        "s3_get" => s3::get(&aws, job),
        "s3_import" => s3::import(&aws, job),
        "s3_put" => s3::put(&aws, job),
        "s3_list" => s3::list(&aws, job),
        "s3_delete" => s3::delete(&aws, job),
        "s3_presign" => s3::presign(&aws, job),
        "lambda_invoke" => lambda::invoke(&aws, job),
        "sqs_send" => messaging::sqs_send(&aws, job),
        "sqs_receive" => messaging::sqs_receive(&aws, job),
        "sqs_delete" => messaging::sqs_delete(&aws, job),
        "sns_publish" => messaging::sns_publish(&aws, job),
        "events_put" => messaging::events_put(&aws, job),
        "sfn_start" => sfn::start(&aws, job),
        "sfn_describe" => sfn::describe(&aws, job),
        "dynamodb_get" => dynamodb::get(&aws, job),
        "dynamodb_put" => dynamodb::put(&aws, job),
        "dynamodb_query" => dynamodb::query(&aws, job),
        "batch_submit" => jobs::batch_submit(&aws, job),
        "ecs_run_task" => jobs::ecs_run_task(&aws, job),
        "sagemaker_process" => sagemaker::process(&aws, job),
        "sagemaker_transform" => sagemaker::transform(&aws, job),
        "machine" => machine::answer(&aws, job),
        other => Err(Fault::setup(
            "AWS",
            format!("this plugin has no node `{other}`"),
        )),
    };
    r.unwrap_or_else(|f| f.reply())
}

/// A param as text: the input port of the same name when it is wired, else the param (`""` when neither).
pub fn text<'a>(job: &'a Value, key: &str) -> &'a str {
    match job["inputs"][key].as_str().map(str::trim) {
        Some(v) if !v.is_empty() => v,
        _ => job["params"][key].as_str().unwrap_or("").trim(),
    }
}

/// A param as JSON: the input of the same name when wired, else the param; text that is JSON is read as JSON.
/// `None` when neither is set.
pub fn value(job: &Value, key: &str) -> Option<Value> {
    let read = |v: &Value| match v {
        Value::Null => None,
        Value::String(s) if s.trim().is_empty() => None,
        Value::String(s) => Some(serde_json::from_str(s).unwrap_or_else(|_| json!(s))),
        v => Some(v.clone()),
    };
    read(&job["inputs"][key]).or_else(|| read(&job["params"][key]))
}

/// A param that must be set.
pub fn need<'a>(job: &'a Value, key: &str, what: &str) -> Result<&'a str, Fault> {
    match text(job, key) {
        "" => Err(Fault::setup(
            what,
            format!("the param `{key}` isn't set: set it on the node, or wire a value to it"),
        )),
        v => Ok(v),
    }
}

/// `params` keys that are AWS request fields, copied as they are (snake_case) when set.
pub fn pass(job: &Value, keys: &[&str], into: &mut Value) {
    for k in keys {
        let v = &job["params"][*k];
        let set = match v {
            Value::Null => false,
            Value::String(s) => !s.trim().is_empty(),
            Value::Object(o) => !o.is_empty(),
            Value::Array(a) => !a.is_empty(),
            _ => true,
        };
        if set {
            into[*k] = v.clone();
        }
    }
}

/// `{name}`, `{stem}`, `{ext}`, `{id}`, `{kind}`, `{digest}` and `{date}` (YYYY-MM-DD) filled from the item's
/// resource.
pub fn fill(template: &str, job: &Value) -> String {
    let r = &job["resource"];
    let name = r["name"].as_str().unwrap_or("");
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, e),
        _ => (name, ""),
    };
    let (_, date) = fusion_compute_kit::sigv4::stamps(fusion_compute_kit::job::now() as u64);
    let date = format!("{}-{}-{}", &date[..4], &date[4..6], &date[6..]);
    template
        .replace("{name}", name)
        .replace("{stem}", stem)
        .replace("{ext}", ext)
        .replace("{id}", &r["id"].as_i64().unwrap_or(0).to_string())
        .replace("{kind}", r["kind"].as_str().unwrap_or(""))
        .replace("{digest}", r["digest"].as_str().unwrap_or(""))
        .replace("{date}", &date)
}

/// A reply with these outputs.
pub fn outputs(o: Value) -> Value {
    json!({ "outputs": o })
}

#[cfg(test)]
mod tests;
