//! What the node does with a job (see main.rs).
//!
//! The API, as OpenAI documents it (read 2026-12-07): `POST /files` (multipart: `purpose=fine-tune`, `file`; JSON
//! Lines only, at most 512 MB), `POST /fine_tuning/jobs` (`model`, `training_file`, `validation_file`, `suffix` (1 to
//! 64 characters), `seed`, `method: {type: supervised, supervised: {hyperparameters: {n_epochs, batch_size,
//! learning_rate_multiplier}}}`), `GET /fine_tuning/jobs/{id}` (`status`: validating_files, queued, running, pausing,
//! paused, succeeded, failed, cancelled; `fine_tuned_model`, `trained_tokens`, `error: {code, message, param}`,
//! `estimated_finish`), `POST /fine_tuning/jobs/{id}/cancel`, `DELETE /files/{id}`. At least 10 examples. Azure
//! OpenAI serves the same under `https://<resource>/openai/v1` with an `api-key` header and takes `trainingType`.

use fusion_compute_kit::job::{self, fail, need, pending, setting};
use fusion_compute_kit::net::{self, status, why};
use serde_json::{Value, json};

/// OpenAI's training prices, USD per million tokens (its pricing page, read 2026-12-07), by model name prefix.
pub const PRICES: [(&str, f64); 4] = [
    ("gpt-4.1-mini", 5.0),
    ("gpt-4.1", 25.0),
    ("gpt-4o-mini", 3.0),
    ("gpt-4o", 25.0),
];
/// What `n_epochs: auto` is counted as, before a run (an estimate; OpenAI picks by the data's size).
pub const AUTO_EPOCHS: f64 = 3.0;
/// The fewest examples a job takes.
pub const MIN_EXAMPLES: usize = 10;

struct Ctx<'a> {
    base: String,
    key: &'a str,
    azure_key: bool,
}

impl Ctx<'_> {
    fn call(&self, method: &str, path: &str, extra: Value) -> Value {
        let mut req = json!({"method": method, "url": format!("{}{path}", self.base),
                             "headers": {"accept": "application/json"}});
        if self.azure_key {
            req["headers"]["api-key"] = json!(self.key);
        } else {
            req["headers"]["authorization"] = json!(format!("Bearer {}", self.key));
        }
        if let (Some(r), Some(e)) = (req.as_object_mut(), extra.as_object()) {
            for (k, v) in e {
                if k == "headers" {
                    if let (Some(h), Some(more)) = (r["headers"].as_object_mut(), v.as_object()) {
                        h.extend(more.clone());
                    }
                } else {
                    r.insert(k.clone(), v.clone());
                }
            }
        }
        net::call(&req)
    }

    fn json_call(&self, method: &str, path: &str, body: &Value) -> Value {
        self.call(
            method,
            path,
            json!({"body": body.to_string(), "headers": {"content-type": "application/json"}}),
        )
    }

    /// The uploaded files deleted (best effort: what's left, in words).
    fn delete_files(&self, ck: &Value) -> Vec<String> {
        ck["files"]
            .as_array()
            .into_iter()
            .flatten()
            .filter_map(Value::as_str)
            .filter_map(|id| {
                let r = self.call("DELETE", &format!("/files/{id}"), json!({}));
                (!matches!(status(&r), 200..=299 | 404)).then(|| {
                    format!(
                        "{} (delete the file {id} on the server yourself: it holds your dataset)",
                        why("deleting an uploaded file", &r)
                    )
                })
            })
            .collect()
    }
}

/// An API error's own message, else the status and the start of the body.
fn said(what: &str, r: &Value) -> String {
    match net::body_json(r)["error"]["message"].as_str() {
        Some(m) => format!("{what}: {m} (HTTP {})", status(r)),
        None => why(what, r),
    }
}

fn ctx(job: &Value) -> Result<Ctx<'_>, String> {
    Ok(Ctx {
        base: match setting(job, "base_url") {
            "" => "https://api.openai.com/v1".into(),
            b => b.trim_end_matches('/').to_string(),
        },
        key: need(job, "api_key", "The API key")?,
        azure_key: setting(job, "auth") == "api-key",
    })
}

fn model(job: &Value) -> &str {
    match job["params"]["model"].as_str().map(str::trim) {
        Some(m) if !m.is_empty() => m,
        _ => match setting(job, "model") {
            "" => "gpt-4.1-mini-2025-04-14",
            m => m,
        },
    }
}

/// The training price per million tokens: the owner's own, else the table's (estimated); None when unknown.
pub fn price(job: &Value) -> Option<(f64, bool)> {
    if let Some(p) = job["settings"]["usd_per_million"]
        .as_f64()
        .filter(|p| *p > 0.0)
    {
        return Some((p, false));
    }
    let m = model(job);
    PRICES
        .iter()
        .find(|(prefix, _)| m.starts_with(prefix))
        .map(|(_, p)| (*p, true))
}

fn epochs(job: &Value) -> Option<u64> {
    job["params"]["epochs"]
        .as_u64()
        .filter(|e| (1..=50).contains(e))
}

fn max_seconds(job: &Value) -> f64 {
    job["settings"]["max_hours"]
        .as_f64()
        .unwrap_or(24.0)
        .clamp(1.0, 168.0)
        * 3600.0
}

pub fn answer(job: &Value) -> Value {
    let c = match ctx(job) {
        Ok(c) => c,
        Err(e) => return fail(e),
    };
    let ck = job["checkpoint"].clone();
    match job["params"]["action"].as_str().unwrap_or("start") {
        "quote" => quote(job),
        "start" if ck.is_null() => start(job, &c),
        "start" | "poll" => poll(job, &c, ck),
        "stop" => stop(&c, &ck),
        other => fail(format!("unknown action `{other}`")),
    }
}

/// What a run may cost: `params.tokens` (the training file's tokens, as Fusion counted them) × the epochs × the
/// price. Billed by the token, not the hour: `usd` is the most, `usd_per_hour` 0.
fn quote(job: &Value) -> Value {
    let Some((per_m, estimated)) = price(job) else {
        return fail(format!(
            "Fusion doesn't know what training {} costs: set \"Training price per million tokens\" in the plugin's \
             settings (Settings › Plugins)",
            model(job)
        ));
    };
    let tokens = job["params"]["tokens"].as_f64().unwrap_or(0.0).max(0.0);
    let n = epochs(job).map_or(AUTO_EPOCHS, |e| e as f64);
    let usd = tokens * n * per_m / 1e6;
    json!({"outputs": {
        "usd": usd,
        "usd_per_hour": 0.0,
        "max_hours": max_seconds(job) / 3600.0,
        "estimated": estimated || epochs(job).is_none(),
        "what": format!("{} on {:.0} tokens × {} epochs at ${per_m}/M", model(job), tokens,
                        epochs(job).map_or("about 3".to_string(), |e| e.to_string())),
    }})
}

/// A work-folder file uploaded for fine-tuning: its id. The multipart body is written beside it and sent as a file.
fn upload(c: &Ctx<'_>, work: &str, name: &str) -> Result<String, String> {
    let path = format!("{work}/{name}");
    let data = std::fs::read(&path).map_err(|e| format!("{name}: {e}"))?;
    let lines = data
        .split(|b| *b == b'\n')
        .filter(|l| !l.is_empty())
        .count();
    if name.starts_with("train") && lines < MIN_EXAMPLES {
        return Err(format!(
            "{name} has {lines} examples; fine-tuning takes at least {MIN_EXAMPLES}"
        ));
    }
    let boundary = format!("fusion{:x}", job::now() as u64 ^ data.len() as u64);
    let mut body = format!(
        "--{boundary}\r\nContent-Disposition: form-data; name=\"purpose\"\r\n\r\nfine-tune\r\n--{boundary}\r\n\
         Content-Disposition: form-data; name=\"file\"; filename=\"{name}\"\r\nContent-Type: application/jsonl\r\n\r\n"
    )
    .into_bytes();
    body.extend_from_slice(&data);
    body.extend_from_slice(format!("\r\n--{boundary}--\r\n").as_bytes());
    let form = format!("{name}.form");
    std::fs::write(format!("{work}/{form}"), &body).map_err(|e| format!("{form}: {e}"))?;
    let r = c.call(
        "POST",
        "/files",
        json!({"body_file": format!("/work/{form}"),
               "headers": {"content-type": format!("multipart/form-data; boundary={boundary}")}}),
    );
    let _ = std::fs::remove_file(format!("{work}/{form}"));
    net::body_json(&r)["id"]
        .as_str()
        .filter(|_| status(&r) / 100 == 2)
        .map(str::to_string)
        .ok_or_else(|| said(&format!("uploading {name}"), &r))
}

fn start(job: &Value, c: &Ctx<'_>) -> Value {
    let work = job["work"].as_str().unwrap_or("/work");
    let train = job["params"]["train"].as_str().unwrap_or("train.jsonl");
    let mut ck = json!({"files": [], "started": job::now(), "usd_per_hour": 0.0, "model": model(job),
                        "max_s": max_seconds(job)});
    let train_id = match upload(c, work, train) {
        Ok(id) => id,
        Err(e) => return fail(e),
    };
    ck["files"] = json!([train_id]);
    let mut body = json!({"model": model(job), "training_file": train_id});
    if let Some(v) = job["params"]["validation"]
        .as_str()
        .filter(|v| !v.is_empty())
        && std::fs::metadata(format!("{work}/{v}")).is_ok_and(|m| m.len() > 0)
    {
        match upload(c, work, v) {
            Ok(id) => {
                body["validation_file"] = json!(id);
                if let Some(a) = ck["files"].as_array_mut() {
                    a.push(json!(id));
                }
            }
            Err(e) => {
                let left = c.delete_files(&ck);
                return fail(if left.is_empty() {
                    e
                } else {
                    format!("{e}; {}", left.join("; "))
                });
            }
        }
    }
    let suffix = job::slug(job["params"]["suffix"].as_str().unwrap_or(""), 64);
    if !suffix.is_empty() {
        body["suffix"] = json!(suffix);
    }
    if let Some(seed) = job["params"]["seed"].as_u64() {
        body["seed"] = json!(seed);
    }
    let mut hp = json!({});
    if let Some(e) = epochs(job) {
        hp["n_epochs"] = json!(e);
    }
    body["method"] = json!({"type": "supervised", "supervised": {"hyperparameters": hp}});
    match setting(job, "extra") {
        "" => {}
        extra => match serde_json::from_str::<Value>(extra) {
            Ok(Value::Object(m)) => {
                if let Some(b) = body.as_object_mut() {
                    b.extend(m);
                }
            }
            _ => {
                let left = c.delete_files(&ck);
                let mut e = "the plugin's \"Extra JSON\" setting isn't a JSON object".to_string();
                if !left.is_empty() {
                    e = format!("{e}; {}", left.join("; "));
                }
                return fail(e);
            }
        },
    }
    let r = c.json_call("POST", "/fine_tuning/jobs", &body);
    let Some(id) = net::body_json(&r)["id"]
        .as_str()
        .filter(|_| status(&r) / 100 == 2)
        .map(str::to_string)
    else {
        let left = c.delete_files(&ck);
        let mut e = said("starting the fine-tuning job", &r);
        if !left.is_empty() {
            e = format!("{e}; {}", left.join("; "));
        }
        return fail(e);
    };
    ck["job"] = json!(id);
    ck["message"] = json!(format!("fine-tuning job {id} on {} queued", model(job)));
    pending(ck, 60)
}

/// What the run cost: its trained tokens at the price (when one is known).
fn billed(job: &Value, d: &Value) -> Value {
    let tokens = d["trained_tokens"].as_f64().unwrap_or(0.0);
    let mut facts = json!({"trained_tokens": tokens});
    if let Some((per_m, estimated)) = price(job) {
        facts["usd"] = json!(tokens * per_m / 1e6);
        facts["estimated"] = json!(estimated);
    }
    facts
}

fn poll(job: &Value, c: &Ctx<'_>, mut ck: Value) -> Value {
    let Some(id) = ck["job"].as_str().map(str::to_string) else {
        return fail("the checkpoint names no fine-tuning job: start again");
    };
    let r = c.call("GET", &format!("/fine_tuning/jobs/{id}"), json!({}));
    if status(&r) / 100 != 2 {
        ck["message"] = json!(said("asking for the job", &r));
        return pending(ck, 120);
    }
    let d = net::body_json(&r);
    match d["status"].as_str().unwrap_or("") {
        "succeeded" => {
            let Some(name) = d["fine_tuned_model"].as_str() else {
                return job::fail_with("the job succeeded but named no model", billed(job, &d));
            };
            let work = job["work"].as_str().unwrap_or("/work");
            let out = json!({"model": name, "base": d["model"], "job": id,
                             "trained_tokens": d["trained_tokens"], "result_files": d["result_files"]});
            if let Err(e) = std::fs::write(format!("{work}/model.json"), out.to_string()) {
                return fail(format!("model.json: {e}"));
            }
            let left = c.delete_files(&ck);
            let mut facts = billed(job, &d);
            facts["model"] = json!(name);
            if !left.is_empty() {
                facts["warning"] = json!(left.join("; "));
            }
            job::done("model.json", facts)
        }
        s @ ("failed" | "cancelled") => {
            let left = c.delete_files(&ck);
            let mut m = match d["error"]["message"].as_str() {
                Some(e) => format!("the fine-tuning job {s}: {e}"),
                None => format!("the fine-tuning job was {s}"),
            };
            if !left.is_empty() {
                m = format!("{m}; {}", left.join("; "));
            }
            job::fail_with(m, billed(job, &d))
        }
        s => {
            let elapsed = job::now() - ck["started"].as_f64().unwrap_or(0.0);
            if elapsed > ck["max_s"].as_f64().unwrap_or(86_400.0) {
                let _ = c.call("POST", &format!("/fine_tuning/jobs/{id}/cancel"), json!({}));
                let left = c.delete_files(&ck);
                let mut m = format!(
                    "the job hadn't finished after {:.0} hours, so it was cancelled",
                    elapsed / 3600.0
                );
                if !left.is_empty() {
                    m = format!("{m}; {}", left.join("; "));
                }
                return job::fail_with(m, billed(job, &d));
            }
            let finish = d["estimated_finish"]
                .as_f64()
                .map(|t| (t - job::now()) / 60.0)
                .filter(|m| *m > 0.0)
                .map(|m| format!(", about {m:.0} min left"))
                .unwrap_or_default();
            ck["message"] = json!(match s {
                "running" => format!("fine-tuning ({:.0} min so far{finish})", elapsed / 60.0),
                "validating_files" => "the server is checking the files".to_string(),
                "" => "waiting for the server".to_string(),
                s => s.replace('_', " "),
            });
            pending(ck, 60)
        }
    }
}

fn stop(c: &Ctx<'_>, ck: &Value) -> Value {
    let mut left = Vec::new();
    if let Some(id) = ck["job"].as_str() {
        let r = c.call("POST", &format!("/fine_tuning/jobs/{id}/cancel"), json!({}));
        // a job that already ended can't be cancelled: that's fine
        if !matches!(status(&r), 200..=299 | 400 | 404 | 409) {
            left.push(said("cancelling the job", &r));
        }
    }
    left.extend(c.delete_files(ck));
    if left.is_empty() {
        job::stopped()
    } else {
        fail(left.join("; "))
    }
}

#[cfg(test)]
mod tests;
